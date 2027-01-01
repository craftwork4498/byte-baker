//! The recipe tree and path-addressed editing helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::value::Value;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Recipe {
    pub steps: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "lowercase")]
pub enum Node {
    Op(OpCall),
    /// `if c1 {..} elif c2 {..} else {..}`
    If {
        branches: Vec<IfBranch>,
        otherwise: Vec<Node>,
    },
    /// Run every branch on a copy of the input; result is a list.
    Fork {
        branches: Vec<Vec<Node>>,
    },
    /// Run body on each element of a list.
    Map {
        body: Vec<Node>,
    },
    /// Keep list elements for which the condition is truthy.
    Filter {
        cond: Cond,
    },
    /// Run body; on error run `catch` on the original input (with `$error` set).
    Try {
        body: Vec<Node>,
        catch: Vec<Node>,
    },
    /// `replace(pattern) { .. }`: run body on each match and put the results
    /// back in the text. `call` is a `replace` call without `with`.
    Replace {
        call: OpCall,
        body: Vec<Node>,
    },
    /// Drop the current record unless the condition holds (like grep).
    Where {
        cond: Cond,
    },
    /// Drop the current record.
    Skip,
    /// A `# comment` line, kept so that formatting and the web UI preserve
    /// it. Passes its value through. `text` is what follows `# `.
    /// `trailing`: written at the end of the previous step's line.
    Comment {
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        trailing: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OpCall {
    pub op: String,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
    #[serde(default)]
    pub disabled: bool,
    /// Arguments bound to variables at run time (`equals($tail)`): arg name -> variable name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IfBranch {
    pub cond: Cond,
    pub body: Vec<Node>,
}

/// A condition: a sub-pipeline run on a copy of the current value, whose
/// result's truthiness is used.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Cond {
    #[serde(default)]
    pub negate: bool,
    pub steps: Vec<Node>,
}

impl Node {
    pub fn op(name: &str) -> Node {
        Node::Op(OpCall { op: name.into(), ..Default::default() })
    }

    pub fn op_with(name: &str, args: impl IntoIterator<Item = (&'static str, Value)>) -> Node {
        Node::Op(OpCall {
            op: name.into(),
            args: args.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            ..Default::default()
        })
    }

    /// Empty instances of the control-flow constructs, as used by the UI palette.
    pub fn empty_if() -> Node {
        Node::If { branches: vec![IfBranch { cond: Cond::default(), body: vec![] }], otherwise: vec![] }
    }
    pub fn empty_fork() -> Node {
        Node::Fork { branches: vec![vec![], vec![]] }
    }
    pub fn empty_map() -> Node {
        Node::Map { body: vec![] }
    }
    pub fn empty_filter() -> Node {
        Node::Filter { cond: Cond::default() }
    }
    pub fn empty_try() -> Node {
        Node::Try { body: vec![], catch: vec![] }
    }
    pub fn empty_replace() -> Node {
        Node::Replace { call: OpCall { op: "replace".into(), ..Default::default() }, body: vec![] }
    }
    pub fn empty_where() -> Node {
        Node::Where { cond: Cond::default() }
    }
    pub fn comment(text: &str) -> Node {
        Node::Comment { text: text.into(), trailing: false }
    }

    /// The operation call of an op, or of `replace` with a block.
    pub fn call(&self) -> Option<&OpCall> {
        match self {
            Node::Op(call) | Node::Replace { call, .. } => Some(call),
            _ => None,
        }
    }

    pub fn call_mut(&mut self) -> Option<&mut OpCall> {
        match self {
            Node::Op(call) | Node::Replace { call, .. } => Some(call),
            _ => None,
        }
    }

    /// Display name of the node ("from_base64", "if", "fork" ...).
    pub fn label(&self) -> &str {
        match self {
            Node::Op(c) => &c.op,
            Node::If { .. } => "if",
            Node::Fork { .. } => "fork",
            Node::Map { .. } => "map",
            Node::Filter { .. } => "filter",
            Node::Try { .. } => "try",
            Node::Replace { .. } => "replace",
            Node::Where { .. } => "where",
            Node::Skip => "skip",
            Node::Comment { .. } => "comment",
        }
    }

    pub fn slot(&self, slot: Slot) -> Option<&Vec<Node>> {
        match (self, slot) {
            (Node::If { branches, .. }, Slot::Cond(i)) => branches.get(i).map(|b| &b.cond.steps),
            (Node::If { branches, .. }, Slot::Branch(i)) => branches.get(i).map(|b| &b.body),
            (Node::If { otherwise, .. }, Slot::Alt) => Some(otherwise),
            (Node::Fork { branches }, Slot::Branch(i)) => branches.get(i),
            (Node::Map { body } | Node::Replace { body, .. }, Slot::Main) => Some(body),
            (Node::Filter { cond } | Node::Where { cond }, Slot::Cond(0)) => Some(&cond.steps),
            (Node::Try { body, .. }, Slot::Main) => Some(body),
            (Node::Try { catch, .. }, Slot::Alt) => Some(catch),
            _ => None,
        }
    }

    pub fn slot_mut(&mut self, slot: Slot) -> Option<&mut Vec<Node>> {
        match (self, slot) {
            (Node::If { branches, .. }, Slot::Cond(i)) => branches.get_mut(i).map(|b| &mut b.cond.steps),
            (Node::If { branches, .. }, Slot::Branch(i)) => branches.get_mut(i).map(|b| &mut b.body),
            (Node::If { otherwise, .. }, Slot::Alt) => Some(otherwise),
            (Node::Fork { branches }, Slot::Branch(i)) => branches.get_mut(i),
            (Node::Map { body } | Node::Replace { body, .. }, Slot::Main) => Some(body),
            (Node::Filter { cond } | Node::Where { cond }, Slot::Cond(0)) => Some(&mut cond.steps),
            (Node::Try { body, .. }, Slot::Main) => Some(body),
            (Node::Try { catch, .. }, Slot::Alt) => Some(catch),
            _ => None,
        }
    }
}

/// A child list of a control-flow node.
///
/// | node   | slots |
/// |--------|-------|
/// | if     | `Cond(i)` condition of branch i, `Branch(i)` body of branch i, `Alt` else |
/// | fork   | `Branch(i)` |
/// | map, replace | `Main` |
/// | filter, where | `Cond(0)` |
/// | try    | `Main` body, `Alt` catch |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Slot {
    Main,
    Alt,
    Cond(usize),
    Branch(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PathSeg {
    Idx(usize),
    Slot(Slot),
}

/// Path to a node or node-list in a recipe.
///
/// A *node path* alternates `Idx, Slot, Idx, …` and ends in `Idx`.
/// A *list path* is empty (root) or ends in `Slot`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct NodePath(pub Vec<PathSeg>);

impl NodePath {
    pub fn root() -> Self {
        NodePath(vec![])
    }
    pub fn child(&self, seg: PathSeg) -> Self {
        let mut v = self.0.clone();
        v.push(seg);
        NodePath(v)
    }
    pub fn idx(&self, i: usize) -> Self {
        self.child(PathSeg::Idx(i))
    }
    pub fn slot(&self, s: Slot) -> Self {
        self.child(PathSeg::Slot(s))
    }
    /// For a node path, split into (list path, index).
    pub fn split_last(&self) -> Option<(NodePath, usize)> {
        match self.0.last() {
            Some(PathSeg::Idx(i)) => Some((NodePath(self.0[..self.0.len() - 1].to_vec()), *i)),
            _ => None,
        }
    }
    pub fn starts_with(&self, other: &NodePath) -> bool {
        self.0.starts_with(&other.0)
    }
}

impl fmt::Display for NodePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("root");
        }
        for (n, seg) in self.0.iter().enumerate() {
            if n > 0 {
                f.write_str(".")?;
            }
            match seg {
                PathSeg::Idx(i) => write!(f, "{i}")?,
                PathSeg::Slot(Slot::Main) => f.write_str("body")?,
                PathSeg::Slot(Slot::Alt) => f.write_str("else")?,
                PathSeg::Slot(Slot::Cond(i)) => write!(f, "cond{i}")?,
                PathSeg::Slot(Slot::Branch(i)) => write!(f, "branch{i}")?,
            }
        }
        Ok(())
    }
}

impl Recipe {
    /// Split at the first top-level, enabled `collect` step: the steps to
    /// run per record, and the steps to run once on the list of their results.
    pub fn split_collect(&self) -> Option<(Recipe, Recipe)> {
        let at = self.steps.iter().position(|n| matches!(n, Node::Op(c) if c.op == "collect" && !c.disabled))?;
        let (head, tail) = self.steps.split_at(at);
        Some((Recipe { steps: head.to_vec() }, Recipe { steps: tail[1..].to_vec() }))
    }

    pub fn list(&self, path: &NodePath) -> Option<&Vec<Node>> {
        let mut cur = &self.steps;
        let mut node: Option<&Node> = None;
        for seg in &path.0 {
            match *seg {
                PathSeg::Idx(i) => node = Some(cur.get(i)?),
                PathSeg::Slot(s) => cur = node?.slot(s)?,
            }
        }
        matches!(path.0.last(), None | Some(PathSeg::Slot(_))).then_some(cur)
    }

    pub fn list_mut(&mut self, path: &NodePath) -> Option<&mut Vec<Node>> {
        if !matches!(path.0.last(), None | Some(PathSeg::Slot(_))) {
            return None;
        }
        let mut cur = &mut self.steps;
        let mut segs = path.0.iter();
        while let Some(seg) = segs.next() {
            let PathSeg::Idx(i) = *seg else { return None };
            let Some(PathSeg::Slot(s)) = segs.next() else { return None };
            cur = cur.get_mut(i)?.slot_mut(*s)?;
        }
        Some(cur)
    }

    pub fn node(&self, path: &NodePath) -> Option<&Node> {
        let (lp, i) = path.split_last()?;
        self.list(&lp)?.get(i)
    }

    pub fn node_mut(&mut self, path: &NodePath) -> Option<&mut Node> {
        let (lp, i) = path.split_last()?;
        self.list_mut(&lp)?.get_mut(i)
    }

    /// Insert `node` into the list at `list` at position `idx` (clamped).
    /// Insert `node` at `list[idx]`. An inserted comment gets a line of its
    /// own, and so does a trailing comment that `node` now comes before.
    pub fn insert(&mut self, list: &NodePath, idx: usize, mut node: Node) -> bool {
        match self.list_mut(list) {
            Some(l) => {
                let idx = idx.min(l.len());
                if let Node::Comment { trailing, .. } = &mut node {
                    *trailing = false;
                }
                l.insert(idx, node);
                detach_comment(l, idx + 1);
                true
            }
            None => false,
        }
    }

    /// Remove the node at `path`. A trailing comment after it gets a line of
    /// its own, rather than moving to the end of the step before.
    pub fn remove(&mut self, path: &NodePath) -> Option<Node> {
        let (lp, i) = path.split_last()?;
        let l = self.list_mut(&lp)?;
        let node = (i < l.len()).then(|| l.remove(i))?;
        detach_comment(l, i);
        Some(node)
    }

    /// Move the node at `from` to `to_list[to_idx]`, where `to_idx` is
    /// interpreted *before* removal. Refuses to move a node into itself.
    pub fn move_node(&mut self, from: &NodePath, to_list: &NodePath, mut to_idx: usize) -> bool {
        if to_list.starts_with(from) {
            return false;
        }
        let Some((from_list, from_idx)) = from.split_last() else { return false };
        if self.list(to_list).is_none() {
            return false;
        }
        // If the target list is affected by removing `from`, adjust it.
        let mut to_list = to_list.clone();
        if to_list.0.len() > from_list.0.len()
            && to_list.starts_with(&from_list)
            && let PathSeg::Idx(i) = &mut to_list.0[from_list.0.len()]
            && *i > from_idx
        {
            *i -= 1;
        }
        if to_list == from_list && to_idx > from_idx {
            to_idx -= 1;
        }
        let Some(node) = self.remove(from) else { return false };
        self.insert(&to_list, to_idx, node)
    }
}

/// A trailing comment at `l[i]` no longer follows its step: give it its own line.
fn detach_comment(l: &mut [Node], i: usize) {
    if let Some(Node::Comment { trailing, .. }) = l.get_mut(i) {
        *trailing = false;
    }
}

/// Variables every record has, plus `$error` (set in `catch`) and `$files`
/// (set with `--slurp`).
pub const BUILTIN_VARS: &[&str] = &["file", "name", "line", "index", "error", "files"];

impl Node {
    /// The node's child lists, in order.
    pub fn children(&self) -> Vec<&Vec<Node>> {
        match self {
            Node::Op(_) | Node::Skip | Node::Comment { .. } => vec![],
            Node::If { branches, otherwise } => {
                branches.iter().flat_map(|b| [&b.cond.steps, &b.body]).chain([otherwise]).collect()
            }
            Node::Fork { branches } => branches.iter().collect(),
            Node::Map { body } | Node::Replace { body, .. } => vec![body],
            Node::Filter { cond } | Node::Where { cond } => vec![&cond.steps],
            Node::Try { body, catch } => vec![body, catch],
        }
    }
}

impl Recipe {
    /// Variables the recipe reads but neither sets itself (with `save`) nor
    /// gets as a built-in: the ones a caller should supply, like
    /// `bytebaker run -v name=value`. Found in variable arguments (`equals($x)`),
    /// `{$x}` in templates and `$x` in jq filters or any other text argument.
    pub fn free_variables(&self) -> BTreeSet<String> {
        fn scan_text(s: &str, out: &mut BTreeSet<String>) {
            let mut rest = s;
            while let Some(i) = rest.find('$') {
                rest = &rest[i + 1..];
                let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
                let name = &rest[..len];
                if name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    out.insert(name.to_string());
                }
                rest = &rest[len..];
            }
        }
        fn walk(nodes: &[Node], read: &mut BTreeSet<String>, saved: &mut BTreeSet<String>) {
            for n in nodes {
                if let Some(call) = n.call() {
                    read.extend(call.vars.values().cloned());
                    for v in call.args.values() {
                        if let Value::Text(s) = v {
                            scan_text(s, read);
                        }
                    }
                    if call.op == "save"
                        && let Some(Value::Text(name)) = call.args.get("name")
                    {
                        saved.insert(name.clone());
                    }
                }
                for list in n.children() {
                    walk(list, read, saved);
                }
            }
        }
        let (mut read, mut saved) = (BTreeSet::new(), BTreeSet::new());
        walk(&self.steps, &mut read, &mut saved);
        // jq's own `$ENV` and `$__loc__` aren't recipe variables.
        read.retain(|v| !saved.contains(v) && !BUILTIN_VARS.contains(&v.as_str()) && v != "ENV" && v != "__loc__");
        read
    }

    /// Names of the enabled operations anywhere in the recipe, each once,
    /// sorted.
    pub fn op_names(&self) -> BTreeSet<String> {
        fn walk(nodes: &[Node], out: &mut BTreeSet<String>) {
            for n in nodes {
                if let Some(call) = n.call()
                    && !call.disabled
                {
                    out.insert(call.op.clone());
                }
                for list in n.children() {
                    walk(list, out);
                }
            }
        }
        let mut out = BTreeSet::new();
        walk(&self.steps, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Recipe {
        Recipe {
            steps: vec![
                Node::op("trim"),
                Node::Fork { branches: vec![vec![Node::op("to_hex")], vec![Node::op("md5"), Node::op("upper")]] },
                Node::op("join"),
            ],
        }
    }

    #[test]
    fn addressing() {
        let r = sample();
        let p = NodePath::root().idx(1).slot(Slot::Branch(1)).idx(1);
        assert_eq!(r.node(&p).unwrap().label(), "upper");
        assert_eq!(p.to_string(), "1.branch1.1");
        assert!(r.list(&NodePath::root().idx(1)).is_none());
    }

    #[test]
    fn trailing_comments_stay_with_their_step() {
        let note = |trailing| Node::Comment { text: "loud".into(), trailing };
        let root = NodePath::root();
        let r0 = Recipe { steps: vec![Node::op("upper"), note(true), Node::op("reverse")] };
        // Removing the step leaves the comment on a line of its own.
        let mut r = r0.clone();
        r.remove(&root.idx(0));
        assert_eq!(r.steps, [note(false), Node::op("reverse")]);
        // So does putting a step between them.
        let mut r = r0.clone();
        assert!(r.insert(&root, 1, Node::op("trim")));
        assert_eq!(r.steps[2], note(false));
        // A moved comment gets its own line too.
        let mut r = r0.clone();
        assert!(r.move_node(&root.idx(1), &root, 3));
        assert_eq!(r.steps, [Node::op("upper"), Node::op("reverse"), note(false)]);
        // Other edits leave it alone.
        let mut r = r0;
        r.remove(&root.idx(2));
        assert_eq!(r.steps[1], note(true));
    }

    #[test]
    fn moving() {
        let mut r = sample();
        // move "join" (2) into fork branch 0 at end
        let ok = r.move_node(&NodePath::root().idx(2), &NodePath::root().idx(1).slot(Slot::Branch(0)), 9);
        assert!(ok);
        assert_eq!(r.steps.len(), 2);
        // move "trim" (0) into fork (which shifts from 1 to 0)
        let ok = r.move_node(&NodePath::root().idx(0), &NodePath::root().idx(1).slot(Slot::Branch(1)), 0);
        assert!(ok);
        assert_eq!(r.steps.len(), 1);
        let Node::Fork { branches } = &r.steps[0] else { panic!() };
        assert_eq!(branches[0].iter().map(Node::label).collect::<Vec<_>>(), ["to_hex", "join"]);
        assert_eq!(branches[1].iter().map(Node::label).collect::<Vec<_>>(), ["trim", "md5", "upper"]);
        // can't move into self
        assert!(!r.move_node(&NodePath::root().idx(0), &NodePath::root().idx(0).slot(Slot::Branch(0)), 0));
        // reorder in same list: move index 0 to after index 1
        let mut r = sample();
        r.move_node(&NodePath::root().idx(0), &NodePath::root(), 2);
        assert_eq!(r.steps.iter().map(Node::label).collect::<Vec<_>>(), ["fork", "trim", "join"]);
    }

    #[test]
    fn free_variables() {
        let r = crate::dsl::parse(
            r#"
            save("seen")
            where equals($want)
            format("{$prefix}: {} {$file} {$seen}")
            try { jq(". + $n | tostring + $ENV.HOME") } catch { format("{$error}") }
            replace("x$", with="$1")
            "#,
        )
        .unwrap();
        let free: Vec<_> = r.free_variables().into_iter().collect();
        assert_eq!(free, ["n", "prefix", "want"]);
    }

    #[cfg(feature = "net")]
    #[test]
    fn op_names_include_nested_and_skip_disabled() {
        let mut r =
            crate::dsl::parse("trim\nif contains(\"x\") { http_get } else { map { dns_lookup } }\nupper").unwrap();
        let Node::Op(call) = &mut r.steps[2] else { panic!() };
        call.disabled = true;
        let names: Vec<_> = r.op_names().into_iter().collect();
        assert_eq!(names, ["contains", "dns_lookup", "http_get", "trim"]);
    }
}
