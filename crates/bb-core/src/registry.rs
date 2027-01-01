//! Operation metadata, argument binding and the global registry.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{PoisonError, RwLock};

use futures::future::LocalBoxFuture;
use serde::Serialize;

use crate::dsl::KEYWORDS;
use crate::error::{Error, Result};
use crate::exec::{Ctx, Env};
use crate::value::{Kind, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Category {
    Encoding,
    Text,
    Hashing,
    Crypto,
    Bitwise,
    Compression,
    Data,
    List,
    Math,
    Time,
    Logic,
    State,
    Network,
    System,
}

impl Category {
    pub const ALL: &'static [Category] = &[
        Category::Encoding,
        Category::Text,
        Category::Hashing,
        Category::Crypto,
        Category::Bitwise,
        Category::Compression,
        Category::Data,
        Category::List,
        Category::Math,
        Category::Time,
        Category::Logic,
        Category::State,
        Category::Network,
        Category::System,
    ];
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// The type of an operation argument.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "kind", content = "choices", rename_all = "lowercase")]
pub enum ArgKind {
    Text,
    Int,
    Float,
    Bool,
    Choice(&'static [&'static str]),
}

/// Default value of an argument.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Dflt {
    /// The argument must be supplied.
    Required,
    Null,
    Text(&'static str),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Dflt {
    pub fn to_value(self) -> Option<Value> {
        Some(match self {
            Dflt::Required => return None,
            Dflt::Null => Value::Null,
            Dflt::Text(s) => Value::Text(s.into()),
            Dflt::Int(i) => Value::Int(i),
            Dflt::Float(f) => Value::Float(f),
            Dflt::Bool(b) => Value::Bool(b),
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ArgSpec {
    pub name: &'static str,
    #[serde(flatten)]
    pub kind: ArgKind,
    pub default: Dflt,
    pub help: &'static str,
}

impl ArgSpec {
    pub const fn text(name: &'static str, default: &'static str, help: &'static str) -> Self {
        ArgSpec { name, kind: ArgKind::Text, default: Dflt::Text(default), help }
    }
    pub const fn text_req(name: &'static str, help: &'static str) -> Self {
        ArgSpec { name, kind: ArgKind::Text, default: Dflt::Required, help }
    }
    pub const fn int(name: &'static str, default: i64, help: &'static str) -> Self {
        ArgSpec { name, kind: ArgKind::Int, default: Dflt::Int(default), help }
    }
    pub const fn bool(name: &'static str, default: bool, help: &'static str) -> Self {
        ArgSpec { name, kind: ArgKind::Bool, default: Dflt::Bool(default), help }
    }
    pub const fn choice(
        name: &'static str,
        choices: &'static [&'static str],
        default: &'static str,
        help: &'static str,
    ) -> Self {
        ArgSpec { name, kind: ArgKind::Choice(choices), default: Dflt::Text(default), help }
    }

    /// Check (and lightly coerce) a supplied value against this spec.
    pub fn check(&self, v: Value) -> Result<Value> {
        let bad = |v: &Value| Error::Arg(format!("`{}` expects {}, got {}", self.name, self.kind_name(), v.kind()));
        if v == Value::Null && self.default == Dflt::Null {
            return Ok(v);
        }
        Ok(match self.kind {
            ArgKind::Text => match v {
                Value::Text(_) => v,
                Value::Int(_) | Value::Float(_) | Value::Bool(_) => Value::Text(v.into_text()?),
                _ => return Err(bad(&v)),
            },
            ArgKind::Int => Value::Int(v.as_i64().map_err(|_| bad(&v))?),
            ArgKind::Float => Value::Float(v.as_f64().map_err(|_| bad(&v))?),
            ArgKind::Bool => match v {
                Value::Bool(_) => v,
                _ => return Err(bad(&v)),
            },
            ArgKind::Choice(choices) => match &v {
                Value::Text(s) if choices.contains(&s.as_str()) => v,
                _ => {
                    return Err(Error::Arg(format!(
                        "`{}` must be one of {}, got {}",
                        self.name,
                        choices.join("|"),
                        v.render_json(false)
                    )));
                }
            },
        })
    }

    pub fn kind_name(&self) -> String {
        match self.kind {
            ArgKind::Text => "text".into(),
            ArgKind::Int => "int".into(),
            ArgKind::Float => "float".into(),
            ArgKind::Bool => "bool".into(),
            ArgKind::Choice(c) => c.join("|"),
        }
    }
}

pub type SyncFn = fn(Value, &Args) -> Result<Value>;
pub type AsyncFn = fn(Value, Args, Ctx) -> LocalBoxFuture<'static, Result<Value>>;

#[derive(Clone, Copy)]
pub enum Runner {
    Sync(SyncFn),
    Async(AsyncFn),
}

impl fmt::Debug for Runner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Runner::Sync(_) => "Sync",
            Runner::Async(_) => "Async",
        })
    }
}

/// Static description of an operation.
#[derive(Debug, Serialize)]
pub struct OpDef {
    pub name: &'static str,
    pub category: Category,
    pub description: &'static str,
    pub args: &'static [ArgSpec],
    pub input: Kind,
    pub output: Kind,
    #[serde(skip)]
    pub run: Runner,
}

impl OpDef {
    pub fn arg(&self, name: &str) -> Option<&ArgSpec> {
        self.args.iter().find(|a| a.name == name)
    }

    /// Validate supplied arguments and fill in defaults.
    pub fn bind(&self, given: &BTreeMap<String, Value>) -> Result<Args> {
        for k in given.keys() {
            if self.arg(k).is_none() {
                return Err(Error::Arg(format!(
                    "`{}` has no argument `{k}` (expected one of: {})",
                    self.name,
                    self.args.iter().map(|a| a.name).collect::<Vec<_>>().join(", ")
                )));
            }
        }
        let mut out = BTreeMap::new();
        for spec in self.args {
            let v = match given.get(spec.name) {
                Some(v) => spec.check(v.clone())?,
                None => spec
                    .default
                    .to_value()
                    .ok_or_else(|| Error::Arg(format!("`{}` requires argument `{}`", self.name, spec.name)))?,
            };
            out.insert(spec.name.to_string(), v);
        }
        Ok(Args(std::rc::Rc::new(out), Env::default()))
    }

    /// Whether `v` equals the declared default for argument `name`.
    pub fn is_default(&self, name: &str, v: &Value) -> bool {
        self.arg(name).and_then(|a| a.default.to_value()).as_ref() == Some(v)
    }
}

/// Bound, validated arguments with all defaults filled in, plus the
/// record's variable environment. Cloning is two reference-count bumps, so a
/// plan binds arguments once and reuses them for every record.
#[derive(Debug, Clone, Default)]
pub struct Args(pub std::rc::Rc<BTreeMap<String, Value>>, pub Env);

impl Args {
    pub fn get(&self, name: &str) -> &Value {
        self.0.get(name).unwrap_or(&Value::Null)
    }
    pub fn str(&self, name: &str) -> &str {
        match self.get(name) {
            Value::Text(s) => s,
            _ => "",
        }
    }
    pub fn opt_str(&self, name: &str) -> Option<&str> {
        match self.get(name) {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }
    pub fn int(&self, name: &str) -> i64 {
        self.get(name).as_i64().unwrap_or(0)
    }
    pub fn bool(&self, name: &str) -> bool {
        self.get(name).truthy()
    }
    /// Variables of the current record (`$file`, `$line`, `save(...)`d values).
    pub fn env(&self) -> &Env {
        &self.1
    }
}

/// Lookup table of all operations.
#[derive(Clone)]
pub struct Registry {
    ops: BTreeMap<&'static str, &'static OpDef>,
}

impl Registry {
    fn build() -> Self {
        let mut reg = Registry { ops: BTreeMap::new() };
        for group in crate::ops::ALL {
            reg.add(group).unwrap_or_else(|e| panic!("{e}"));
        }
        reg
    }

    fn add(&mut self, ops: &'static [OpDef]) -> Result<(), RegisterError> {
        for op in ops {
            let mut chars = op.name.chars();
            let word = chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !word || KEYWORDS.contains(&op.name) {
                return Err(RegisterError::Name(op.name));
            }
            match self.ops.insert(op.name, op) {
                Some(prev) if !std::ptr::eq(prev, op) => return Err(RegisterError::Taken(op.name)),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&'static OpDef> {
        self.ops.get(name).copied()
    }

    pub fn lookup(&self, name: &str) -> Result<&'static OpDef> {
        self.get(name).ok_or_else(|| Error::UnknownOp(name.to_string()))
    }

    pub fn iter(&self) -> impl Iterator<Item = &'static OpDef> + '_ {
        self.ops.values().copied()
    }

    pub fn by_category(&self, cat: Category) -> impl Iterator<Item = &'static OpDef> + '_ {
        self.iter().filter(move |o| o.category == cat)
    }
}

/// Whether an operation matches a search query, as typed in the web UI's
/// palette. Every word of the query must appear in the name, description or
/// category (so "bitwise" lists the whole category). Case is ignored, and `_`,
/// `-` and spaces are interchangeable: "From base64", "from-base64" and
/// "frombase64" all find `from_base64`.
pub fn search_matches(query: &str, name: &str, description: &str, category: &str) -> bool {
    let is_sep = |c: char| c.is_whitespace() || c == '_' || c == '-';
    let query = query.to_lowercase();
    let name = name.to_lowercase();
    let compact = |s: &str| s.chars().filter(|&c| !is_sep(c)).collect::<String>();
    if compact(&name).contains(&compact(&query)) {
        return true;
    }
    let haystack = format!("{} {} {}", name.replace(is_sep, " "), description.to_lowercase(), category.to_lowercase());
    query.split(is_sep).filter(|w| !w.is_empty()).all(|w| haystack.contains(w))
}

/// The global registry. Replaced, never changed, when ops are added.
static REGISTRY: RwLock<Option<&'static Registry>> = RwLock::new(None);

/// The global operation registry: the built-in operations and those added
/// with [`register`].
pub fn registry() -> &'static Registry {
    if let Some(reg) = *REGISTRY.read().unwrap_or_else(PoisonError::into_inner) {
        return reg;
    }
    let mut slot = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    slot.get_or_insert_with(|| Box::leak(Box::new(Registry::build())))
}

/// Why [`register`] refused an operation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegisterError {
    /// There is another operation with this name.
    #[error("there is already an operation called `{0}`")]
    Taken(&'static str),
    /// Recipes couldn't call it: names are lower-case ASCII letters, digits and
    /// `_`, start with a letter, and aren't keywords.
    #[error("`{0}` can't be the name of an operation")]
    Name(&'static str),
}

/// Add operations to the global registry, for programs that embed this
/// crate. They then work like the built-in ones: recipes can call them, and
/// [`registry`] lists them with their arguments and descriptions.
///
/// Call it once at start-up, before parsing recipes that use them. Adding the
/// same operations again does nothing. On an error none of `ops` are added.
///
/// ```
/// use bb_core::registry::{ArgSpec, Args, Category, OpDef, Runner};
/// use bb_core::{Ctx, Kind, Result, Value, dsl, register, run};
///
/// fn greet(v: Value, args: &Args) -> Result<Value> {
///     Ok(format!("{}, {}!", args.str("greeting"), v.into_text()?).into())
/// }
///
/// static OPS: &[OpDef] = &[OpDef {
///     name: "greet",
///     category: Category::Text,
///     description: "Greet someone by name.",
///     args: &[ArgSpec::text("greeting", "Hello", "What to say")],
///     input: Kind::Text,
///     output: Kind::Text,
///     run: Runner::Sync(greet),
/// }];
///
/// register(OPS).unwrap();
/// let recipe = dsl::parse("trim | greet(\"Hi\")").unwrap();
/// let out = futures::executor::block_on(run(&recipe, " Ada ".into(), &Ctx::new(false)));
/// assert_eq!(out.unwrap(), Some(Value::from("Hi, Ada!")));
/// ```
pub fn register(ops: &'static [OpDef]) -> Result<(), RegisterError> {
    let mut slot = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    let current = slot.get_or_insert_with(|| Box::leak(Box::new(Registry::build())));
    if ops.iter().all(|op| current.get(op.name).is_some_and(|known| std::ptr::eq(known, op))) {
        return Ok(());
    }
    let mut next = current.clone();
    next.add(ops)?;
    // The old one stays allocated: others may hold it, and programs register
    // a handful of times at most.
    *slot = Some(Box::leak(Box::new(next)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // These tests run on wasm32 too (`mise run test:wasm`).
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    fn shout(v: Value, args: &Args) -> Result<Value> {
        Ok(format!("{}{}", v.into_text()?.to_uppercase(), args.str("mark")).into())
    }

    const MARK: &[ArgSpec] = &[ArgSpec::text("mark", "!", "What to end with")];

    const fn extra(name: &'static str) -> OpDef {
        OpDef {
            name,
            category: Category::Text,
            description: "Shout it.",
            args: MARK,
            input: Kind::Text,
            output: Kind::Text,
            run: Runner::Sync(shout),
        }
    }

    #[test]
    fn registered_ops_work_like_built_in_ones() {
        static OPS: &[OpDef] = &[extra("test_shout")];
        let before = registry();
        assert!(crate::dsl::parse("test_shout").is_err());
        register(OPS).unwrap();
        let added = registry();
        register(OPS).unwrap();
        assert!(added.get("test_shout").is_some() && registry().get("upper").is_some());
        assert!(before.get("test_shout").is_none());
        assert_eq!(find("shout it"), ["test_shout"]);

        let recipe = crate::dsl::parse("trim | test_shout(mark=\"?\")").unwrap();
        assert_eq!(crate::dsl::print(&recipe), "trim\ntest_shout(mark=\"?\")\n");
        let run = |r| futures::executor::block_on(crate::run(r, " hey ".into(), &Ctx::new(false)));
        assert_eq!(run(&recipe).unwrap(), Some("HEY?".into()));
        assert!(crate::dsl::parse("test_shout(volume=11)").is_err());
    }

    #[test]
    fn bad_registrations_add_nothing() {
        static TAKEN: &[OpDef] = &[extra("test_first"), extra("upper")];
        static TWICE: &[OpDef] = &[extra("test_twice"), extra("test_twice")];
        static KEYWORD: &[OpDef] = &[extra("if")];
        static SPACED: &[OpDef] = &[extra("test shout")];
        static EMPTY: &[OpDef] = &[extra("")];
        assert_eq!(register(TAKEN), Err(RegisterError::Taken("upper")));
        assert_eq!(register(TWICE), Err(RegisterError::Taken("test_twice")));
        assert_eq!(register(KEYWORD), Err(RegisterError::Name("if")));
        assert_eq!(register(SPACED), Err(RegisterError::Name("test shout")));
        assert_eq!(register(EMPTY), Err(RegisterError::Name("")));
        for name in ["test_first", "test_twice", "if"] {
            assert!(registry().get(name).is_none(), "{name}");
        }
    }

    fn find(query: &str) -> Vec<&'static str> {
        let reg = super::registry();
        reg.iter()
            .filter(|o| search_matches(query, o.name, o.description, &o.category.to_string()))
            .map(|o| o.name)
            .collect()
    }

    #[test]
    fn search() {
        for q in ["", "from_base64", "From base64", "from-base64", "FROMBASE64", "base64 from"] {
            assert!(find(q).contains(&"from_base64"), "{q:?}");
        }
        assert!(!find("from base64").contains(&"to_base64"));
        // A category name lists the whole category.
        let bitwise = find("Bitwise");
        assert!(bitwise.contains(&"xor") && bitwise.contains(&"invert_bits"));
        // Words can come from different places: category and name.
        assert!(find("hashing sha").contains(&"sha256"));
        assert!(find("zzqx nonsense").is_empty());
        assert!(search_matches("if", "if", "Branch", "Control flow"));
        assert!(search_matches("control", "map", "Apply to each item", "Control flow"));
    }
}
