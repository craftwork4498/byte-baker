//! Recipe executor.
//!
//! A run produces `Ok(Some(value))`, `Ok(None)` when the record was dropped
//! by `skip`/`where` (like a non-matching line in grep), or an error.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use futures::future::{LocalBoxFuture, try_join_all};
use futures::stream::{self, StreamExt, TryStreamExt};

use crate::ast::{Cond, Node, NodePath, OpCall, PathSeg, Recipe, Slot};
use crate::error::{Error, ExecError};
use crate::registry::{Args, OpDef, Runner, registry};
use crate::value::Value;

/// Platform options for a run.
#[derive(Debug, Clone)]
pub struct Options {
    pub allow_net: bool,
    /// Allow the `exec` operation to run local programs (CLI only).
    pub allow_exec: bool,
    /// DNS-over-HTTPS JSON endpoint.
    pub doh_url: String,
    /// Items a `map` block with network or exec steps runs at once.
    pub map_jobs: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            allow_net: true,
            allow_exec: false,
            doh_url: "https://cloudflare-dns.com/dns-query".into(),
            map_jobs: 8,
        }
    }
}

/// Execution context shared by all operations and records in a run.
#[derive(Clone)]
pub struct Ctx(Rc<CtxInner>);

struct CtxInner {
    opts: Options,
    /// Built on first use: creating a client loads TLS roots, which recipes
    /// without network steps (and each worker thread) shouldn't pay for.
    #[cfg(feature = "net")]
    http: std::cell::OnceCell<reqwest::Client>,
}

impl Default for Ctx {
    fn default() -> Self {
        Ctx::with_options(Options::default())
    }
}

impl Ctx {
    pub fn new(allow_net: bool) -> Self {
        Ctx::with_options(Options { allow_net, ..Options::default() })
    }

    pub fn with_options(opts: Options) -> Self {
        Ctx(Rc::new(CtxInner {
            opts,
            #[cfg(feature = "net")]
            http: std::cell::OnceCell::new(),
        }))
    }

    pub fn allow_net(&self) -> bool {
        self.0.opts.allow_net
    }
    pub fn allow_exec(&self) -> bool {
        self.0.opts.allow_exec
    }
    pub fn doh_url(&self) -> &str {
        &self.0.opts.doh_url
    }
    pub fn map_jobs(&self) -> usize {
        self.0.opts.map_jobs.max(1)
    }
    #[cfg(feature = "net")]
    pub fn http(&self) -> &reqwest::Client {
        self.0.http.get_or_init(reqwest::Client::new)
    }
}

/// Metadata about the record being processed, exposed lazily as the
/// built-in variables `$file`, `$name` (basename), `$line` and `$index`.
#[derive(Debug, Clone)]
pub struct RecordMeta {
    pub file: Rc<str>,
    pub line: Option<usize>,
    pub index: usize,
}

impl RecordMeta {
    fn get(&self, name: &str) -> Option<Value> {
        Some(match name {
            "file" => Value::Text(self.file.to_string()),
            "name" => Value::Text(
                std::path::Path::new(&*self.file)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| self.file.to_string()),
            ),
            "line" => Value::Int(self.line? as i64),
            "index" => Value::Int(self.index as i64),
            _ => return None,
        })
    }
}

/// Per-record variables: values set with `save("name")` (or by the host),
/// then the record's [`RecordMeta`] built-ins, then run-wide globals
/// (e.g. `bytebaker run -v name=value`). Read with `$name` / `{$name}`.
///
/// Creating one per record costs a single allocation; built-ins are only
/// materialised when read. `map` items and `fork` branches get a copy of the
/// local variables, so writes inside them do not leak out (and concurrent
/// items cannot race).
#[derive(Debug, Clone, Default)]
pub struct Env(Rc<EnvInner>);

/// Values kept across the records of one run, for the stateful ops
/// (`acc_add`, `between`, `changed`, …). A host shares one `State` between
/// the environments of a run's records; a recipe that uses it must run its
/// records in order (see [`Plan::is_stateful`]).
#[derive(Debug, Default, Clone)]
pub struct State(Rc<RefCell<BTreeMap<String, Value>>>);

impl State {
    pub fn get(&self, key: &str) -> Option<Value> {
        self.0.borrow().get(key).cloned()
    }

    pub fn set(&self, key: &str, v: Value) {
        self.0.borrow_mut().insert(key.to_string(), v);
    }

    /// Change a value in place (`None` when it isn't set yet).
    pub fn update<R>(&self, key: &str, f: impl FnOnce(&mut Option<Value>) -> R) -> R {
        let mut map = self.0.borrow_mut();
        let mut slot = map.remove(key);
        let r = f(&mut slot);
        if let Some(v) = slot {
            map.insert(key.to_string(), v);
        }
        r
    }
}

#[derive(Debug, Default)]
struct EnvInner {
    vars: RefCell<BTreeMap<String, Value>>,
    meta: Option<RecordMeta>,
    globals: Option<Rc<BTreeMap<String, Value>>>,
    /// Set by `stop`; shared with `map`/`fork` copies so a stop anywhere in
    /// the record ends the run.
    stop: Rc<std::cell::Cell<bool>>,
    state: State,
}

impl Env {
    pub fn new(vars: impl IntoIterator<Item = (String, Value)>) -> Self {
        Env(Rc::new(EnvInner { vars: RefCell::new(vars.into_iter().collect()), ..Default::default() }))
    }

    /// An empty environment using `state` (for a run whose records share one environment).
    pub fn with_state(state: &State) -> Self {
        Env(Rc::new(EnvInner { state: state.clone(), ..Default::default() }))
    }

    /// An environment for one record, sharing `globals` and `state` across records.
    pub fn for_record(meta: RecordMeta, globals: Option<Rc<BTreeMap<String, Value>>>, state: &State) -> Self {
        Env(Rc::new(EnvInner {
            vars: RefCell::default(),
            meta: Some(meta),
            globals,
            state: state.clone(),
            ..Default::default()
        }))
    }

    /// Make this the environment of another record, as
    /// [`Env::for_record`] would, without allocating. Only works when nothing
    /// else holds this environment (the last record is finished with it);
    /// returns whether it did.
    pub fn reuse_for(&mut self, meta: RecordMeta) -> bool {
        let Some(inner) = Rc::get_mut(&mut self.0) else { return false };
        let Some(stop) = Rc::get_mut(&mut inner.stop) else { return false };
        stop.set(false);
        inner.vars.get_mut().clear();
        inner.meta = Some(meta);
        true
    }

    /// The run's state (see [`State`]).
    pub fn state(&self) -> &State {
        &self.0.state
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        if let Some(v) = self.0.vars.borrow().get(name) {
            return Some(v.clone());
        }
        self.0
            .meta
            .as_ref()
            .and_then(|m| m.get(name))
            .or_else(|| self.0.globals.as_ref().and_then(|g| g.get(name).cloned()))
    }

    pub fn set(&self, name: &str, v: Value) {
        self.0.vars.borrow_mut().insert(name.to_string(), v);
    }

    /// An independent copy of the local variables (built-ins and globals are shared).
    pub fn fork(&self) -> Env {
        Env(Rc::new(EnvInner {
            vars: RefCell::new(self.0.vars.borrow().clone()),
            meta: self.0.meta.clone(),
            globals: self.0.globals.clone(),
            stop: self.0.stop.clone(),
            state: self.0.state.clone(),
        }))
    }

    /// Ask the host to end the run after this record (the `stop` op).
    pub fn stop(&self) {
        self.0.stop.set(true);
    }

    /// Whether `stop` ran for this record.
    pub fn stopped(&self) -> bool {
        self.0.stop.get()
    }
}

/// Result of running a recipe on one record: `None` means the record was dropped.
pub type Outcome = Result<Option<Value>, ExecError>;

/// Run a recipe against an input value with an empty environment.
pub async fn run(recipe: &Recipe, input: Value, ctx: &Ctx) -> Outcome {
    run_with(recipe, input, ctx, &Env::default()).await
}

/// Run a recipe against an input value with the given variables.
///
/// For many records, build a [`Plan`] once and call [`Plan::run`] instead.
pub async fn run_with(recipe: &Recipe, input: Value, ctx: &Ctx, env: &Env) -> Outcome {
    Plan::new(recipe)?.run(input, ctx, env).await
}

/// Like [`run_with`], calling `on_step(i, value)` after each top-level step
/// `i` with its result (`None`: the record was dropped there). A step that
/// fails returns the error without a call; steps after a drop or an error
/// aren't run. The UI uses this to preview the value at each step.
pub async fn run_traced(
    recipe: &Recipe,
    input: Value,
    ctx: &Ctx,
    env: &Env,
    on_step: &mut dyn FnMut(usize, Option<&Value>),
) -> Outcome {
    match Plan::new(recipe) {
        Ok(plan) => plan.run_traced(input, ctx, env, on_step).await,
        // A step that can't be set up (an unknown op, a bad or missing
        // argument) would stop the whole run before it starts. Run the steps
        // before it anyway, so their results can be shown; an error among
        // them comes first, otherwise the setup error is returned.
        Err(e) => {
            let at = match e.path.0.first() {
                Some(PathSeg::Idx(i)) => (*i).min(recipe.steps.len()),
                _ => 0,
            };
            if at > 0 {
                let head = Recipe { steps: recipe.steps[..at].to_vec() };
                if let Ok(plan) = Plan::new(&head) {
                    plan.run_traced(input, ctx, env, on_step).await?;
                }
            }
            Err(e)
        }
    }
}

/// A recipe compiled for repeated execution: operations are resolved and
/// constant arguments bound once, synchronous ops run inline without
/// allocating futures, and node paths are only materialised for errors.
pub struct Plan {
    steps: Vec<PNode>,
    /// Each step's index in the recipe, which also has comments.
    indexes: Vec<usize>,
    uses_vars: bool,
    is_sync: bool,
    stateful: bool,
}

/// Ops that keep state across records (see [`State`]).
pub const STATEFUL_OPS: &[&str] = &["acc_add", "acc_get", "acc_set", "between", "changed", "once", "first_time"];
/// Stateful ops whose state belongs to the op itself: each gets its location
/// as the hidden `@id` argument, to key its state by.
const INSTANCE_OPS: &[&str] = &["between", "changed", "once", "first_time"];

fn any_op(nodes: &[Node], f: &dyn Fn(&str) -> bool) -> bool {
    nodes.iter().any(|n| match n {
        Node::Op(call) => !call.disabled && f(&call.op),
        Node::If { branches, otherwise } => {
            branches.iter().any(|b| any_op(&b.cond.steps, f) || any_op(&b.body, f)) || any_op(otherwise, f)
        }
        Node::Fork { branches } => branches.iter().any(|b| any_op(b, f)),
        Node::Map { body } => any_op(body, f),
        Node::Replace { call, body } => f(&call.op) || any_op(body, f),
        Node::Filter { cond } | Node::Where { cond } => any_op(&cond.steps, f),
        Node::Try { body, catch } => any_op(body, f) || any_op(catch, f),
        Node::Skip | Node::Comment { .. } => false,
    })
}

enum PNode {
    Op(POp),
    Disabled,
    Skip,
    Where(PCond),
    If(Vec<(PCond, Vec<PNode>)>, Vec<PNode>),
    Fork(Vec<Vec<PNode>>),
    /// Body, location, and whether the body is all synchronous (cached).
    Map(Vec<PNode>, NodePath, bool),
    /// The `replace` call, the steps for each match, and whether they're all synchronous.
    Replace(POp, Vec<PNode>, bool),
    Filter(PCond, NodePath),
    Try(Vec<PNode>, Vec<PNode>),
}

struct POp {
    def: &'static OpDef,
    /// Pre-bound arguments (when no argument comes from a variable).
    bound: Option<Args>,
    /// Literal arguments and variable bindings, for per-record binding.
    literal: BTreeMap<String, Value>,
    vars: Vec<(String, String)>,
    path: NodePath,
    /// The op compiled as a borrowing test, for conditions (see `ops::logic::Test`).
    test: Option<crate::ops::logic::Test>,
    /// For `fields` followed by `get("N")`: N, so the field can be picked
    /// without making the others.
    pick: Option<usize>,
    /// For `fields` followed by a `format` that reads fields by number:
    /// render it from the line, without making the fields.
    format: bool,
    /// For `fields` followed by `where`s that each start with `get("N")`
    /// and then a `get("M")`: how many steps that is, so only the fields
    /// they read are made.
    filter_fields: usize,
}

/// See [`Plan::prefilter`].
#[derive(Clone, Debug)]
pub enum Prefilter {
    Literal(Box<memchr::memmem::Finder<'static>>),
    /// `matches` only passes text, and gives an error for a record that
    /// isn't UTF-8, so such records mustn't be skipped (see `skips`).
    Regex(regex::bytes::Regex),
}

impl Prefilter {
    /// Where the first match in `haystack` starts.
    pub fn find(&self, haystack: &[u8]) -> Option<usize> {
        match self {
            Prefilter::Literal(f) => f.find(haystack),
            Prefilter::Regex(re) => re.find(haystack).map(|m| m.start()),
        }
    }

    /// How much of `records` (whole records with no match) can be
    /// skipped: all of it, or for a regex, up to the first record that
    /// isn't valid UTF-8 (which would give an error).
    pub fn skips(&self, records: &[u8], delim: u8) -> usize {
        let Prefilter::Regex(_) = self else { return records.len() };
        match std::str::from_utf8(records) {
            Ok(_) => records.len(),
            Err(e) => memchr::memrchr(delim, &records[..e.valid_up_to()]).map_or(0, |i| i + 1),
        }
    }
}

struct PCond {
    negate: bool,
    steps: Vec<PNode>,
}

impl Plan {
    /// Resolve and validate a recipe. Errors carry the failing node's path.
    pub fn new(recipe: &Recipe) -> Result<Plan, ExecError> {
        let mut uses_vars = false;
        let steps = compile_list(&recipe.steps, &NodePath::root(), &mut uses_vars)?;
        let indexes = (0..recipe.steps.len()).filter(|&i| !matches!(recipe.steps[i], Node::Comment { .. })).collect();
        let is_sync = all_sync(&steps);
        let stateful = any_op(&recipe.steps, &|op| STATEFUL_OPS.contains(&op));
        Ok(Plan { steps, indexes, uses_vars, is_sync, stateful })
    }

    /// True when no operation is asynchronous (network, exec): `run` then
    /// completes on its first poll, so hosts can drive it without a runtime
    /// (e.g. with `futures::FutureExt::now_or_never`).
    pub fn is_sync(&self) -> bool {
        self.is_sync
    }

    /// What every record split at `delim` must contain to get past the
    /// recipe's first step: a leading `where contains(..)` or
    /// `where matches(..)`. A host reading records from a buffer can search
    /// the whole buffer for it, as grep does, and skip the records before
    /// the next match without running them: they would give no output,
    /// errors or variables. A match may still be in a record that fails the
    /// step (the host runs that record as usual), but no record that passes
    /// is skipped.
    pub fn prefilter(&self, delim: u8) -> Option<Prefilter> {
        let PNode::Where(cond) = self.steps.first()? else { return None };
        let [PNode::Op(op)] = &cond.steps[..] else { return None };
        if cond.negate {
            return None;
        }
        match op.test.as_ref()? {
            crate::ops::logic::Test::Contains(f) => {
                let needle = f.needle();
                (!needle.is_empty() && !needle.contains(&delim)).then(|| Prefilter::Literal(f.clone()))
            }
            // Without anchors, a regex that matches a record's text matches
            // the same bytes in the buffer: word boundaries see the
            // delimiter (or a stripped `\r`) as a non-word character, as
            // they see the ends of the text.
            crate::ops::logic::Test::Matches(re) => {
                let hir = regex_syntax::parse(re.as_str()).ok()?;
                if hir.properties().look_set().contains_anchor() {
                    return None;
                }
                regex::bytes::Regex::new(re.as_str()).ok().map(Prefilter::Regex)
            }
            _ => None,
        }
    }

    /// Whether the recipe reads or writes variables. Hosts can skip setting
    /// `$file`/`$line`/... per record when it does not.
    pub fn uses_vars(&self) -> bool {
        self.uses_vars
    }

    /// Whether the recipe keeps state across records (`acc_add`, `between`,
    /// …): its records must then run one at a time, in order, sharing one
    /// [`State`].
    pub fn is_stateful(&self) -> bool {
        self.stateful
    }

    pub async fn run(&self, input: Value, ctx: &Ctx, env: &Env) -> Outcome {
        run_list(&self.steps, input, ctx, env).await
    }

    /// Like [`Plan::run`] for a plan that [`is_sync`](Plan::is_sync), but
    /// without futures, which makes short records faster.
    ///
    /// # Panics
    ///
    /// If the plan has an asynchronous op (network, `exec`).
    pub fn run_sync(&self, input: Value, ctx: &Ctx, env: &Env) -> Outcome {
        run_list_sync(&self.steps, input, ctx, env)
    }

    /// See [`run_traced`].
    pub async fn run_traced(
        &self,
        input: Value,
        ctx: &Ctx,
        env: &Env,
        on_step: &mut dyn FnMut(usize, Option<&Value>),
    ) -> Outcome {
        let mut cur = input;
        for (&i, node) in self.indexes.iter().zip(&self.steps) {
            match run_list(std::slice::from_ref(node), cur, ctx, env).await? {
                Some(v) => {
                    on_step(i, Some(&v));
                    cur = v;
                }
                None => {
                    on_step(i, None);
                    return Ok(None);
                }
            }
        }
        Ok(Some(cur))
    }
}

fn all_sync(nodes: &[PNode]) -> bool {
    nodes.iter().all(|n| match n {
        PNode::Op(op) => matches!(op.def.run, Runner::Sync(_)),
        PNode::Disabled | PNode::Skip => true,
        PNode::Where(c) | PNode::Filter(c, _) => all_sync(&c.steps),
        PNode::If(branches, otherwise) => {
            branches.iter().all(|(c, b)| all_sync(&c.steps) && all_sync(b)) && all_sync(otherwise)
        }
        PNode::Fork(branches) => branches.iter().all(|b| all_sync(b)),
        PNode::Map(_, _, sync) | PNode::Replace(_, _, sync) => *sync,
        PNode::Try(body, catch) => all_sync(body) && all_sync(catch),
    })
}

fn compile_list(nodes: &[Node], path: &NodePath, uses_vars: &mut bool) -> Result<Vec<PNode>, ExecError> {
    // Comments are left out, so they don't come between the steps that the
    // optimisations below (and `Plan::prefilter`) look for. Each step keeps
    // its index in `nodes`, so errors still point at the right one.
    let mut list: Vec<PNode> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| !matches!(n, Node::Comment { .. }))
        .map(|(i, n)| compile_node(n, path.idx(i), uses_vars))
        .collect::<Result<_, _>>()?;
    // `fields | get("N")`: mark the pair, so the field can be picked alone.
    for i in 1..list.len() {
        let n = match &list[i] {
            PNode::Op(get) if get.def.name == "get" => get.bound.as_ref().and_then(|a| {
                a.str("path").parse::<usize>().ok().filter(|_| a.str("path").bytes().all(|b| b.is_ascii_digit()))
            }),
            _ => None,
        };
        if let (Some(n), PNode::Op(fields)) = (n, &mut list[i - 1])
            && fields.def.name == "fields"
            && fields.bound.is_some()
        {
            fields.pick = Some(n);
        }
        // `fields | format("{2} {0}")`: render from the line.
        let by_number = matches!(&list[i], PNode::Op(f) if f.def.name == "format"
            && f.bound.as_ref().is_some_and(|a| crate::ops::text::formats_fields_by_number(a.str("template"))));
        if let (true, PNode::Op(fields)) = (by_number, &mut list[i - 1])
            && fields.def.name == "fields"
            && fields.bound.is_some()
        {
            fields.format = true;
        }
    }
    // `fields | where (get("8") | ...) | get("6")`, awk's `$9 >= 500 {print $7}`.
    for i in 0..list.len() {
        let mut j = i + 1;
        while let Some(PNode::Where(c)) = list.get(j)
            && c.steps.first().and_then(digit_get).is_some()
        {
            j += 1;
        }
        if j > i + 1
            && list.get(j).and_then(digit_get).is_some()
            && let PNode::Op(fields) = &mut list[i]
            && fields.def.name == "fields"
            && fields.bound.is_some()
        {
            fields.filter_fields = j - i;
        }
    }
    Ok(list)
}

/// N, for a `get("N")` step with a plain field number.
fn digit_get(node: &PNode) -> Option<usize> {
    let PNode::Op(op) = node else { return None };
    let path = op.bound.as_ref().filter(|_| op.def.name == "get")?.str("path");
    path.bytes().all(|b| b.is_ascii_digit()).then(|| path.parse().ok()).flatten()
}

/// `fields`, the `where`s and the `get` after it (`rest`, see
/// `POp::filter_fields`) on `v`, making only the fields they read. `None`
/// when a field is missing (or `v` isn't text): nothing has run, and the
/// steps run as usual, with their usual errors and defaults.
fn filter_fields(op: &POp, rest: &[PNode], v: &Value, ctx: &Ctx, env: &Env) -> Option<Outcome> {
    let (Value::Text(s), Some(bound)) = (v, &op.bound) else { return None };
    let parts = crate::ops::text::field_slices(s, &Args(bound.0.clone(), env.clone()))?;
    let field = |node: &PNode| digit_get(node).and_then(|n| parts.get(n));
    let (wheres, last) = rest.split_at(rest.len() - 1);
    let conds: Vec<&PCond> =
        wheres.iter().filter_map(|w| if let PNode::Where(c) = w { Some(c) } else { None }).collect();
    if conds.iter().any(|c| field(&c.steps[0]).is_none()) || field(&last[0]).is_none() {
        return None;
    }
    let run = || {
        for c in conds {
            let start = Value::from(*field(&c.steps[0]).expect("checked above"));
            if !cond_from(c, &c.steps[1..], Cow::Owned(start), ctx, env)? {
                return Ok(None);
            }
        }
        Ok(Some(Value::from(*field(&last[0]).expect("checked above"))))
    };
    Some(run())
}

/// `fields | format(..)` on `v`, given the `format` step `next`: the format
/// step and its result. `None` runs the two steps as usual.
fn fields_formatted<'a>(
    op: &POp,
    next: Option<&'a PNode>,
    v: &Value,
    env: &Env,
) -> Option<(&'a POp, Result<String, Error>)> {
    let (true, Some(PNode::Op(fmt)), Value::Text(s)) = (op.format, next, v) else { return None };
    let (fa, ta) = (op.bound.as_ref()?, fmt.bound.as_ref()?);
    let r = crate::ops::text::format_fields(s, &Args(fa.0.clone(), env.clone()), ta.str("template"), env)?;
    Some((fmt, r))
}

/// `fields | get("N")` on `v`, when the field is there. Otherwise (`None`)
/// the two steps run as usual, and give their usual errors and defaults.
fn picked_field(op: &POp, v: &Value, env: &Env) -> Option<Value> {
    let (n, bound, Value::Text(s)) = (op.pick?, op.bound.as_ref()?, v) else { return None };
    crate::ops::text::nth_field(s, &Args(bound.0.clone(), env.clone()), n).map(Value::Text)
}

fn compile_cond(c: &Cond, path: NodePath, uses_vars: &mut bool) -> Result<PCond, ExecError> {
    Ok(PCond { negate: c.negate, steps: compile_list(&c.steps, &path, uses_vars)? })
}

fn compile_call(call: &OpCall, path: NodePath, uses_vars: &mut bool) -> Result<POp, ExecError> {
    let fail = |e: Error| ExecError { path: path.clone(), op: call.op.clone(), error: e };
    let def = registry().lookup(&call.op).map_err(fail)?;
    let text_uses_var = call.args.values().any(|v| matches!(v, Value::Text(t) if t.contains("{$")));
    // jq filters can read record variables as `$name`.
    let jq_uses_var = def.name == "jq" && call.args.values().any(|v| matches!(v, Value::Text(t) if t.contains('$')));
    // `stop` needs a per-record environment too, to report the stop.
    if !call.vars.is_empty() || text_uses_var || jq_uses_var || matches!(def.name, "save" | "load" | "stop") {
        *uses_vars = true;
    }
    let mut literal = call.args.clone();
    let mut bound = if call.vars.is_empty() { Some(def.bind(&call.args).map_err(fail)?) } else { None };
    if INSTANCE_OPS.contains(&def.name) {
        let id = Value::Text(path.to_string());
        if let Some(a) = &mut bound {
            Rc::make_mut(&mut a.0).insert("@id".into(), id.clone());
        }
        literal.insert("@id".into(), id);
    }
    let vars = call.vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let test = bound.as_ref().and_then(|a| crate::ops::logic::Test::new(def.name, a));
    Ok(POp { def, bound, literal, vars, path, test, pick: None, format: false, filter_fields: 0 })
}

fn compile_node(node: &Node, path: NodePath, uses_vars: &mut bool) -> Result<PNode, ExecError> {
    Ok(match node {
        Node::Op(call) if call.disabled => PNode::Disabled,
        Node::Op(call) => PNode::Op(compile_call(call, path, uses_vars)?),
        Node::Replace { call, body } => {
            if call.op != "replace" || call.args.contains_key("with") || call.vars.contains_key("with") {
                let error = Error::Arg("a block goes with `replace`, without a `with` argument".into());
                return Err(ExecError { path, op: call.op.clone(), error });
            }
            let body = compile_list(body, &path.slot(Slot::Main), uses_vars)?;
            let sync = all_sync(&body);
            PNode::Replace(compile_call(call, path, uses_vars)?, body, sync)
        }
        Node::Skip => PNode::Skip,
        Node::Comment { .. } => PNode::Disabled,
        Node::Where { cond } => PNode::Where(compile_cond(cond, path.slot(Slot::Cond(0)), uses_vars)?),
        Node::If { branches, otherwise } => PNode::If(
            branches
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    Ok((
                        compile_cond(&b.cond, path.slot(Slot::Cond(i)), uses_vars)?,
                        compile_list(&b.body, &path.slot(Slot::Branch(i)), uses_vars)?,
                    ))
                })
                .collect::<Result<_, ExecError>>()?,
            compile_list(otherwise, &path.slot(Slot::Alt), uses_vars)?,
        ),
        Node::Fork { branches } => PNode::Fork(
            branches
                .iter()
                .enumerate()
                .map(|(i, b)| compile_list(b, &path.slot(Slot::Branch(i)), uses_vars))
                .collect::<Result<_, ExecError>>()?,
        ),
        Node::Map { body } => {
            let body = compile_list(body, &path.slot(Slot::Main), uses_vars)?;
            let sync = all_sync(&body);
            PNode::Map(body, path, sync)
        }
        Node::Filter { cond } => PNode::Filter(compile_cond(cond, path.slot(Slot::Cond(0)), uses_vars)?, path),
        Node::Try { body, catch } => {
            // `catch` may read $error.
            PNode::Try(
                compile_list(body, &path.slot(Slot::Main), uses_vars)?,
                compile_list(catch, &path.slot(Slot::Alt), uses_vars)?,
            )
        }
    })
}

/// The arguments for one run, with any variables filled in.
fn bind_args(op: &POp, env: &Env) -> Result<Args, ExecError> {
    let fail = |e: Error| ExecError { path: op.path.clone(), op: op.def.name.to_string(), error: e };
    Ok(match &op.bound {
        Some(a) => Args(a.0.clone(), env.clone()),
        None => {
            let mut given = op.literal.clone();
            for (arg, var) in &op.vars {
                let v = env
                    .get(var)
                    .ok_or_else(|| fail(Error::Arg(format!("unknown variable ${var} (for argument `{arg}`)"))))?;
                given.insert(arg.clone(), v);
            }
            let id = given.remove("@id");
            let mut a = op.def.bind(&given).map_err(fail)?;
            if let Some(id) = id {
                Rc::make_mut(&mut a.0).insert("@id".into(), id);
            }
            a.1 = env.clone();
            a
        }
    })
}

/// Run an op: sync ops are called directly; async ops are awaited.
async fn run_op(op: &POp, input: Value, ctx: &Ctx, env: &Env) -> Result<Value, ExecError> {
    let fail = |e: Error| ExecError { path: op.path.clone(), op: op.def.name.to_string(), error: e };
    let args = bind_args(op, env)?;
    let input = input.coerce(op.def.input).map_err(fail)?;
    match op.def.run {
        Runner::Sync(f) => f(input, &args).map_err(fail),
        Runner::Async(f) => f(input, args, ctx.clone()).await.map_err(fail),
    }
}

async fn run_list(nodes: &[PNode], input: Value, ctx: &Ctx, env: &Env) -> Outcome {
    let mut cur = input;
    for node in nodes {
        cur = match node {
            PNode::Disabled => cur,
            PNode::Skip => return Ok(None),
            // Fast path: no future allocation for synchronous ops.
            PNode::Op(op) if matches!(op.def.run, Runner::Sync(_)) => {
                let fail = |e: Error| ExecError { path: op.path.clone(), op: op.def.name.to_string(), error: e };
                match (&op.bound, op.def.run) {
                    (Some(a), Runner::Sync(f)) => {
                        let args = Args(a.0.clone(), env.clone());
                        let input = cur.coerce(op.def.input).map_err(fail)?;
                        f(input, &args).map_err(fail)?
                    }
                    _ => run_op(op, cur, ctx, env).await?,
                }
            }
            PNode::Op(op) => run_op(op, cur, ctx, env).await?,
            // Inline rather than in `run_control`, which boxes a future per record.
            PNode::Where(cond) => {
                if !eval_cond(cond, &cur, ctx, env).await? {
                    return Ok(None);
                }
                cur
            }
            other => match run_control(other, cur, ctx, env).await? {
                Some(v) => v,
                None => return Ok(None),
            },
        };
    }
    Ok(Some(cur))
}

/// A condition that drops the record counts as false. Conditions see the
/// value without changing it: when the first step is `get`, only the field it
/// picks is cloned. A condition that is then a single test (`contains`,
/// `matches`…) reads the value in place; otherwise the value is cloned.
async fn eval_cond(cond: &PCond, input: &Value, ctx: &Ctx, env: &Env) -> Result<bool, ExecError> {
    let (steps, start) = match cond_start(cond, input, env)? {
        Ok(done) => return Ok(done),
        Err(rest) => rest,
    };
    let v = run_list_boxed(steps, start.into_owned(), ctx, env).await?;
    Ok(v.is_some_and(|v| v.truthy()) != cond.negate)
}

/// [`eval_cond`] for synchronous plans.
fn eval_cond_sync(cond: &PCond, input: &Value, ctx: &Ctx, env: &Env) -> Result<bool, ExecError> {
    let (steps, start) = match cond_start(cond, input, env)? {
        Ok(done) => return Ok(done),
        Err(rest) => rest,
    };
    cond_from(cond, steps, start, ctx, env)
}

/// The rest of a condition: `steps` (the end of `cond`'s) on `start`.
fn cond_from(cond: &PCond, steps: &[PNode], start: Cow<'_, Value>, ctx: &Ctx, env: &Env) -> Result<bool, ExecError> {
    if let [PNode::Op(op)] = steps
        && let Some(test) = &op.test
        && let Some(r) = test.test(&start)
    {
        let fail = |e: Error| ExecError { path: op.path.clone(), op: op.def.name.to_string(), error: e };
        return Ok(r.map_err(fail)? != cond.negate);
    }
    let v = run_list_sync(steps, start.into_owned(), ctx, env)?;
    Ok(v.is_some_and(|v| v.truthy()) != cond.negate)
}

/// The work a condition can do without running steps: a leading `get` picks
/// its field, and a single test answers in place. Gives the answer, or the
/// steps still to run and the value to run them on.
type CondRest<'a> = (&'a [PNode], Cow<'a, Value>);
fn cond_start<'a>(cond: &'a PCond, input: &'a Value, env: &Env) -> Result<Result<bool, CondRest<'a>>, ExecError> {
    let fail = |op: &POp, e: Error| ExecError { path: op.path.clone(), op: op.def.name.to_string(), error: e };
    let (steps, start) = match cond.steps.first() {
        Some(PNode::Op(op)) if op.def.name == "get" && op.bound.is_some() => {
            let args = Args(op.bound.as_ref().map(|a| a.0.clone()).unwrap_or_default(), env.clone());
            match crate::ops::data::get_ref(input, &args) {
                Some(r) => (&cond.steps[1..], Cow::Owned(r.map_err(|e| fail(op, e))?)),
                None => (&cond.steps[..], Cow::Borrowed(input)),
            }
        }
        Some(PNode::Op(op)) if op.pick.is_some() => match picked_field(op, input, env) {
            Some(field) => (&cond.steps[2..], Cow::Owned(field)),
            None => (&cond.steps[..], Cow::Borrowed(input)),
        },
        _ => (&cond.steps[..], Cow::Borrowed(input)),
    };
    if let [PNode::Op(op)] = steps
        && let Some(test) = &op.test
        && let Some(r) = test.test(&start)
    {
        return Ok(Ok(r.map_err(|e| fail(op, e))? != cond.negate));
    }
    Ok(Err((steps, start)))
}

/// Run `nodes` of a synchronous plan without the async machinery (futures,
/// boxing). Plain ops, `where`, `if` and `skip` run here; other blocks go
/// through the async code, which finishes at once because nothing waits.
fn run_list_sync(nodes: &[PNode], input: Value, ctx: &Ctx, env: &Env) -> Outcome {
    use futures::FutureExt;
    let now = |f: LocalBoxFuture<'_, Outcome>| f.now_or_never().expect("a synchronous plan doesn't wait");
    let mut cur = input;
    let mut nodes = nodes.iter();
    while let Some(node) = nodes.next() {
        cur = match node {
            PNode::Disabled => cur,
            PNode::Skip => return Ok(None),
            // The fused forms first (see `POp::pick`, `filter_fields` and
            // `format`); each falls back to running the op as usual. (Not
            // match guards: `if let` guards need a newer Rust than our MSRV.)
            PNode::Op(op) => {
                if op.pick.is_some()
                    && let Some(field) = picked_field(op, &cur, env)
                {
                    nodes.next(); // the `get`
                    field
                } else if op.filter_fields > 0
                    && let Some(r) = filter_fields(op, &nodes.as_slice()[..op.filter_fields], &cur, ctx, env)
                {
                    for _ in 0..op.filter_fields {
                        nodes.next();
                    }
                    match r? {
                        Some(v) => v,
                        None => return Ok(None),
                    }
                } else if op.format
                    && let Some((fmt, r)) = fields_formatted(op, nodes.as_slice().first(), &cur, env)
                {
                    nodes.next(); // the `format`
                    let fail = |e: Error| ExecError { path: fmt.path.clone(), op: fmt.def.name.to_string(), error: e };
                    Value::Text(r.map_err(fail)?)
                } else {
                    match (&op.bound, op.def.run) {
                        (Some(a), Runner::Sync(f)) => {
                            let fail =
                                |e: Error| ExecError { path: op.path.clone(), op: op.def.name.to_string(), error: e };
                            let input = cur.coerce(op.def.input).map_err(fail)?;
                            f(input, &Args(a.0.clone(), env.clone())).map_err(fail)?
                        }
                        _ => run_op(op, cur, ctx, env).now_or_never().expect("a synchronous plan doesn't wait")?,
                    }
                }
            }
            PNode::Where(cond) => {
                if !eval_cond_sync(cond, &cur, ctx, env)? {
                    return Ok(None);
                }
                cur
            }
            PNode::If(branches, otherwise) => {
                let mut body = otherwise;
                for (cond, b) in branches {
                    if eval_cond_sync(cond, &cur, ctx, env)? {
                        body = b;
                        break;
                    }
                }
                match run_list_sync(body, cur, ctx, env)? {
                    Some(v) => v,
                    None => return Ok(None),
                }
            }
            other => match now(run_control(other, cur, ctx, env))? {
                Some(v) => v,
                None => return Ok(None),
            },
        };
    }
    Ok(Some(cur))
}

fn run_list_boxed<'a>(nodes: &'a [PNode], input: Value, ctx: &'a Ctx, env: &'a Env) -> LocalBoxFuture<'a, Outcome> {
    Box::pin(run_list(nodes, input, ctx, env))
}

fn run_control<'a>(node: &'a PNode, input: Value, ctx: &'a Ctx, env: &'a Env) -> LocalBoxFuture<'a, Outcome> {
    Box::pin(async move {
        let fail =
            |path: &NodePath, label: &str, e: Error| ExecError { path: path.clone(), op: label.into(), error: e };
        match node {
            PNode::Where(cond) => {
                let keep = eval_cond(cond, &input, ctx, env).await?;
                Ok(keep.then_some(input))
            }
            PNode::If(branches, otherwise) => {
                for (cond, body) in branches {
                    if eval_cond(cond, &input, ctx, env).await? {
                        return run_list(body, input, ctx, env).await;
                    }
                }
                run_list(otherwise, input, ctx, env).await
            }
            PNode::Fork(branches) => {
                let futs = branches.iter().map(|b| {
                    let env = env.fork();
                    let input = input.clone();
                    async move { run_list(b, input, ctx, &env).await }
                });
                // A branch that drops the record contributes null, keeping positions stable.
                let vals = try_join_all(futs).await?;
                Ok(Some(Value::List(vals.into_iter().map(|v| v.unwrap_or(Value::Null)).collect())))
            }
            PNode::Map(body, path, sync) => {
                let items = input.into_list().map_err(|e| fail(path, "map", e))?;
                // Items that are dropped are removed: `map` doubles as filter-map.
                if *sync {
                    // Nothing to overlap: run items one by one so only one
                    // item's intermediate values are alive at a time.
                    let mut out = Vec::with_capacity(items.len());
                    for v in items {
                        if let Some(v) = run_list(body, v, ctx, &env.fork()).await? {
                            out.push(v);
                        }
                    }
                    return Ok(Some(Value::List(out)));
                }
                let futs = items.into_iter().map(|v| {
                    let env = env.fork();
                    async move { run_list(body, v, ctx, &env).await }
                });
                let vals: Vec<Option<Value>> = stream::iter(futs).buffered(ctx.map_jobs()).try_collect().await?;
                Ok(Some(Value::List(vals.into_iter().flatten().collect())))
            }
            PNode::Replace(op, body, sync) => {
                let fail = |e| fail(&op.path, op.def.name, e);
                let args = bind_args(op, env)?;
                let text = input.into_text().map_err(fail)?;
                let matches = crate::ops::text::matches(&text, &args).map_err(fail)?;
                let futs = matches.iter().map(|m| {
                    let (env, m) = (env.fork(), &text[m.clone()]);
                    async move { run_list(body, m.into(), ctx, &env).await }
                });
                let jobs = if *sync { 1 } else { ctx.map_jobs() };
                let results: Vec<Option<Value>> = stream::iter(futs).buffered(jobs).try_collect().await?;
                let mut out = String::with_capacity(text.len());
                let mut at = 0;
                for (m, result) in matches.iter().zip(results) {
                    out.push_str(&text[at..m.start]);
                    match result {
                        Some(v) => out.push_str(&v.into_text().map_err(fail)?),
                        // Dropped by `where` or `skip`: leave the match as it was.
                        None => out.push_str(&text[m.clone()]),
                    }
                    at = m.end;
                }
                out.push_str(&text[at..]);
                Ok(Some(Value::Text(out)))
            }
            PNode::Filter(cond, path) => {
                let items = input.into_list().map_err(|e| fail(path, "filter", e))?;
                let mut out = Vec::new();
                for v in items {
                    if eval_cond(cond, &v, ctx, &env.fork()).await? {
                        out.push(v);
                    }
                }
                Ok(Some(Value::List(out)))
            }
            PNode::Try(body, catch) => match run_list(body, input.clone(), ctx, env).await {
                Ok(v) => Ok(v),
                Err(e) => {
                    env.set("error", Value::Text(e.error.to_string()));
                    run_list(catch, input, ctx, env).await
                }
            },
            PNode::Op(_) | PNode::Disabled | PNode::Skip => unreachable!("handled in run_list"),
        }
    })
}

#[cfg(test)]
mod sync_tests {
    use futures::FutureExt;

    use super::*;
    use crate::dsl;

    /// `run_sync` gives exactly what `run` does, results and errors alike.
    #[test]
    fn run_sync_matches_run() {
        let recipes = [
            "upper | trim",
            "where contains(\"b\") | upper",
            "where not contains(\"b\", ignore_case=true)",
            "where (length | compare(\">\", 3))",
            "where (fields | get(\"1\") | equals(\"x\"))",
            "where matches(\"^a\") | skip",
            "if starts_with(\"a\") { upper } elif ends_with(\"c\") { reverse } else { skip }",
            "if contains(\"zz\") { const(1) }",
            "split(\" \") | map { upper } | filter contains(\"B\") | join(\",\")",
            "fork { branch { length } branch { where contains(\"q\") } } | json_stringify",
            "try { from_hex } catch { format(\"bad: {$error}\") }",
            "from_hex",
            "replace(\"b\") { upper }",
            "save(\"x\") | length | format(\"{$x}={}\")",
            "where equals(42)",
            "if contains(\"a\") { stop }",
            "fields | get(\"1\")",
            "fields | get(\"5\")",
            "fields | get(\"5\", default=\"none\") | upper",
            "fields | get(\"-1\")",
            "fields(delimiter=\"b\") | get(\"0\")",
            "where (fields | get(\"2\") | equals(\"x\"))",
            "where (fields | get(\"9\") | equals(\"x\"))",
            "if (fields | get(\"0\") | contains(\"a\")) { const(\"yes\") }",
            "fields | format(\"{2} {0}\")",
            "fields | format(\"{9}|{0}|{{x}}|}\")",
            "fields | format(\"{01}\") | upper",
            "fields(delimiter=\"b\") | format(\"<{1}>\")",
            "fields(delimiter=\"\\\\s\", regex=true) | format(\"{1}\")",
            "fields(delimiter=\"[\", regex=true) | format(\"{0}\")",
            "save(\"x\") | fields | format(\"{$x}:{1}\")",
            "fields | format(\"{$nope}\")",
            "fields | format(\"{0\")",
            "fields | format(\"{-1} {}\")",
            "fields | where (get(\"1\") | equals(\"b\")) | get(\"2\")",
            "fields | where (get(\"0\") | length | compare(\">\", 1)) | where not (get(\"1\") | contains(\"x\")) | get(\"0\") | upper",
            "fields | where (get(\"5\") | equals(\"b\")) | get(\"0\")",
            "fields | where (get(\"0\") | equals(\"a\")) | get(\"7\", default=\"none\")",
            "fields | where (get(\"0\") | compare(\">=\", 1)) | get(\"1\")",
            "fields | where (get(\"0\") | stop) | get(\"1\")",
            "fields(delimiter=\"[\", regex=true) | where (get(\"0\")) | get(\"0\")",
        ];
        let inputs = [
            Value::from("abc"),
            Value::from("a b x"),
            Value::from("zz"),
            Value::from(""),
            Value::Int(42),
            Value::from(" é\u{a0}b \x0bc\td "),
        ];
        for src in recipes {
            let plan = Plan::new(&dsl::parse(src).unwrap()).unwrap();
            assert!(plan.is_sync(), "{src}");
            for input in &inputs {
                let ctx = Ctx::new(false);
                let (e1, e2) = (Env::default(), Env::default());
                let want = plan.run(input.clone(), &ctx, &e1).now_or_never().unwrap();
                let got = plan.run_sync(input.clone(), &ctx, &e2);
                assert_eq!(got, want, "{src} on {input:?}");
                assert_eq!(e1.stopped(), e2.stopped(), "{src} on {input:?}");
            }
        }
    }

    /// Only a leading, plain `where contains(..)` whose text can't span
    /// records, or `where matches(..)` without anchors, gives a prefilter.
    #[test]
    fn prefilter_for_a_leading_contains_or_matches() {
        let pf = |src: &str, delim: u8| Plan::new(&dsl::parse(src).unwrap()).unwrap().prefilter(delim).is_some();
        assert!(pf("where contains(\" 500 \") | upper", b'\n'));
        assert!(pf("where contains(\"a\nb\")", 0));
        assert!(!pf("where contains(\"a\nb\")", b'\n'));
        assert!(!pf("where contains(\"\")", b'\n'));
        assert!(!pf("where not contains(\"a\")", b'\n'));
        assert!(!pf("where contains(\"a\", ignore_case=true)", b'\n'));
        assert!(!pf("upper | where contains(\"A\")", b'\n'));
        assert!(!pf("where (fields | get(\"0\") | contains(\"a\"))", b'\n'));
        assert!(pf("where matches(\"a\")", b'\n'));
        assert!(pf("where matches(\"\\\\buser[0-9]+\\\\b [^ ]+\")", b'\n'));
        assert!(!pf("where matches(\"^a\")", b'\n'));
        assert!(!pf("where matches(\"a$\")", b'\n'));
        assert!(!pf("where matches(\"(?m)a\\\\z\")", b'\n'));
        assert!(!pf("where not matches(\"a\")", b'\n'));
        // Comments don't get in the way.
        assert!(pf("\n# keep 500s\nwhere contains(\" 500 \")  # server errors", b'\n'));
    }

    /// `fields | format(..)` is fused only when the template reads fields by number.
    #[test]
    fn fuses_fields_format_by_number() {
        let fused = |src: &str| {
            let plan = Plan::new(&dsl::parse(src).unwrap()).unwrap();
            matches!(&plan.steps[0], PNode::Op(op) if op.format)
        };
        assert!(fused("fields | format(\"{2} {0}\")"));
        assert!(fused("fields\n# then\nformat(\"{2} {0}\")"));
        assert!(fused("fields(delimiter=\",\") | format(\"{$line}: {1} {{}}\")"));
        assert!(!fused("fields | format(\"{}\")"));
        assert!(!fused("fields | format(\"{-1}\")"));
        assert!(!fused("fields | format(\"{0.x}\")"));
        assert!(!fused("fields | format(\"{0\")"));
        assert!(!fused("fields | upper"));
    }

    #[test]
    fn filters_fields_when_only_gets_read_them() {
        let covered = |src: &str| match &Plan::new(&dsl::parse(src).unwrap()).unwrap().steps[0] {
            PNode::Op(op) => op.filter_fields,
            _ => 0,
        };
        assert_eq!(covered("fields | where (get(\"8\") | compare(\">=\", 500)) | get(\"6\")"), 2);
        assert_eq!(
            covered("fields | where (get(\"1\")) | where not (get(\"2\") | equals(\"x\")) | get(\"0\") | upper"),
            3
        );
        assert_eq!(covered("fields | get(\"6\")"), 0);
        assert_eq!(covered("fields | where (get(\"1\")) | upper"), 0);
        assert_eq!(covered("fields | where (length | compare(\">\", 1)) | get(\"0\")"), 0);
        assert_eq!(covered("fields | where (get(\"-1\")) | get(\"0\")"), 0);
    }
}
