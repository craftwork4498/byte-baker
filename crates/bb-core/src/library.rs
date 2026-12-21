//! The saved-recipe library shared by the web app and the CLI: named
//! recipes with per-line mode, variable defaults and favourites, the JSON
//! bundle the web app exports, and conversion to and from `.bbk` scripts.
//!
//! Storage is up to the host: the web app keeps the bundle in
//! localStorage, the CLI keeps one `.bbk` file per recipe.

use serde_json::{Value as Json, json};

use crate::{Recipe, dsl};

/// Names longer than this (in characters) are refused.
pub const MAX_NAME: usize = 100;

/// One saved recipe. Names are unique within a library.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub name: String,
    /// The recipe in canonical DSL form (`dsl::print`).
    pub recipe: String,
    pub per_line: bool,
    pub vars: Vec<(String, String)>,
    /// An example input to try it on.
    pub input: Option<String>,
    pub favourite: bool,
    /// Milliseconds since the Unix epoch.
    pub updated: f64,
}

impl Saved {
    pub fn to_json(&self) -> Json {
        let mut j = json!({
            "name": self.name,
            "recipe": self.recipe,
            "per_line": self.per_line,
            "vars": self.vars,
            "favourite": self.favourite,
            "updated": self.updated,
        });
        if let Some(i) = &self.input {
            j["input"] = i.as_str().into();
        }
        j
    }

    /// One bundle entry. Fails, saying why, without a usable name or a
    /// recipe that parses; variables with invalid names are dropped.
    pub fn from_json(v: &Json) -> Result<Saved, String> {
        let name = v.get("name").and_then(Json::as_str).unwrap_or_default();
        let name = clean_name(name).map_err(|e| format!("no usable name: {e}"))?;
        let src = v.get("recipe").and_then(Json::as_str).ok_or_else(|| format!("{name:?} has no recipe"))?;
        let recipe = dsl::print(&dsl::parse(src).map_err(|d| format!("{name:?} doesn't parse ({d})"))?);
        let vars = v
            .get("vars")
            .and_then(|v| serde_json::from_value::<Vec<(String, String)>>(v.clone()).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, _)| dsl::valid_var_name(k))
            .collect();
        Ok(Saved {
            name,
            recipe,
            per_line: v.get("per_line").and_then(Json::as_bool).unwrap_or(false),
            vars,
            input: v.get("input").and_then(Json::as_str).map(Into::into),
            favourite: v.get("favourite").and_then(Json::as_bool).unwrap_or(false),
            updated: v.get("updated").and_then(Json::as_f64).unwrap_or(0.0),
        })
    }

    /// A `.bbk` script as a saved recipe, named after the file. The
    /// shebang's `--lines` (or `-l`) sets per-line mode and `# var` header
    /// lines give the variables. An `# input:` line that can't be read is
    /// ignored, as it may be an ordinary comment. Errors start with the file name.
    pub fn from_script(file_name: &str, text: &str, now: f64) -> Result<Saved, String> {
        let recipe = dsl::parse(text).map_err(|e| format!("{file_name}: {e}"))?;
        let per_line = dsl::shebang_args(text).iter().any(|a| a == "--lines" || a == "-l");
        let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
        Ok(Saved {
            name: clean_name(stem).unwrap_or_else(|_| "Imported recipe".into()),
            recipe: dsl::print(&recipe),
            per_line,
            vars: dsl::header_vars(text),
            input: dsl::header_input(text).unwrap_or_default(),
            favourite: false,
            updated: now,
        })
    }

    /// The same recipe, settings and variables (name, example input,
    /// favourite and time aside).
    pub fn same_content(&self, recipe: &str, per_line: bool, vars: &[(String, String)]) -> bool {
        self.recipe == recipe && self.per_line == per_line && self.vars == vars
    }

    /// A one-line summary of at most 90 characters; see [`summary`].
    pub fn summary(&self) -> String {
        summary(&self.recipe, 90)
    }

    /// The recipe as a runnable `.bbk` script: a shebang (with `--lines`
    /// in per-line mode), `# var` lines and any `# input:` line, then the recipe.
    pub fn script(&self) -> String {
        dsl::script(&self.recipe, self.per_line, &self.vars, self.input.as_deref())
    }

    /// The file name for [`Saved::script`]: the name made filename-safe,
    /// plus `.bbk` (`"Find errors!"` -> `Find-errors.bbk`).
    pub fn file_name(&self) -> String {
        format!("{}.bbk", dsl::script_stem(&self.name))
    }
}

/// A one-line summary of a recipe's source: its lines that aren't blank,
/// comments or a lone `}`, trimmed and joined with ` | `, cut to `max`
/// characters with a trailing `…`.
pub fn summary(src: &str, max: usize) -> String {
    let s = src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "}")
        .collect::<Vec<_>>()
        .join(" | ");
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    } else {
        s
    }
}

/// Parse a bundle (the JSON the web app exports): its entries, plus a note
/// for each entry that was skipped and why. Fails if the text isn't JSON or
/// has no `"recipes"` list.
pub fn parse_bundle(text: &str) -> Result<(Vec<Saved>, Vec<String>), String> {
    let v: Json = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let items =
        v.get("recipes").and_then(Json::as_array).ok_or("not a Byte Baker recipe bundle (no \"recipes\" list)")?;
    let (mut ok, mut skipped) = (Vec::new(), Vec::new());
    for (i, item) in items.iter().enumerate() {
        match Saved::from_json(item) {
            Ok(s) => ok.push(s),
            Err(e) => skipped.push(format!("recipe {i}: {e}; skipped")),
        }
    }
    Ok((ok, skipped))
}

/// Whether `text` looks like a JSON bundle rather than a `.bbk` script.
pub fn is_bundle(text: &str) -> bool {
    text.trim_start().starts_with('{')
}

/// Trim a name and check it's usable.
pub fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        Err("Give the recipe a name".into())
    } else if name.chars().count() > MAX_NAME {
        Err(format!("Names can be at most {MAX_NAME} characters"))
    } else {
        Ok(name.to_string())
    }
}

/// A set of saved recipes with unique names.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Library {
    pub items: Vec<Saved>,
}

impl Library {
    pub fn get(&self, name: &str) -> Option<&Saved> {
        self.items.iter().find(|s| s.name == name)
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut Saved> {
        self.items.iter_mut().find(|s| s.name == name)
    }

    /// Favourites first, then by name (case-insensitive).
    pub fn sorted(&self) -> Vec<&Saved> {
        let mut v: Vec<&Saved> = self.items.iter().collect();
        v.sort_by_cached_key(|s| (!s.favourite, s.name.to_lowercase(), s.name.clone()));
        v
    }

    /// `base`, or `base (2)`, `base (3)`… if that's taken.
    pub fn unique_name(&self, base: &str) -> String {
        if self.get(base).is_none() {
            return base.to_string();
        }
        (2..).map(|n| format!("{base} ({n})")).find(|n| self.get(n).is_none()).expect("unbounded")
    }

    /// The saved recipe with exactly this content, if any.
    pub fn find_content(&self, recipe: &str, per_line: bool, vars: &[(String, String)]) -> Option<&Saved> {
        self.items.iter().find(|s| s.same_content(recipe, per_line, vars))
    }

    /// Save under `name`, replacing a recipe of that name (keeping its
    /// favourite mark, and its example input unless there's a new one). Returns whether one was replaced.
    pub fn save(
        &mut self,
        name: &str,
        recipe: &Recipe,
        per_line: bool,
        vars: Vec<(String, String)>,
        input: Option<String>,
        now: f64,
    ) -> Result<bool, String> {
        let name = clean_name(name)?;
        let recipe = dsl::print(recipe);
        if let Some(s) = self.get_mut(&name) {
            let input = input.or_else(|| s.input.take());
            *s = Saved { name, recipe, per_line, vars, input, favourite: s.favourite, updated: now };
            return Ok(true);
        }
        self.items.push(Saved { name, recipe, per_line, vars, input, favourite: false, updated: now });
        Ok(false)
    }

    pub fn rename(&mut self, old: &str, new: &str) -> Result<(), String> {
        let new = clean_name(new)?;
        if new == old {
            return Ok(());
        }
        if self.get(&new).is_some() {
            return Err(format!("There is already a recipe called \u{201c}{new}\u{201d}"));
        }
        self.get_mut(old).ok_or("No such recipe")?.name = new;
        Ok(())
    }

    pub fn remove(&mut self, name: &str) {
        self.items.retain(|s| s.name != name);
    }

    pub fn toggle_favourite(&mut self, name: &str) {
        if let Some(s) = self.get_mut(name) {
            s.favourite = !s.favourite;
        }
    }

    /// Copy `name` as "name copy" (or "name copy (2)"…). Returns the new name.
    pub fn duplicate(&mut self, name: &str, now: f64) -> Option<String> {
        let src = self.get(name)?.clone();
        let new = self.unique_name(&format!("{} copy", src.name));
        self.items.push(Saved { name: new.clone(), favourite: false, updated: now, ..src });
        Some(new)
    }

    pub fn to_json(&self) -> String {
        json!({
            "byte-baker": "recipes",
            "version": 1,
            "recipes": self.items.iter().map(Saved::to_json).collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// Read a bundle, skipping bad entries and merging duplicates as
    /// [`Library::add`] does. `None` if it isn't a bundle at all.
    pub fn from_json(s: &str) -> Option<Library> {
        let mut lib = Library::default();
        for saved in parse_bundle(s).ok()?.0 {
            lib.add(saved);
        }
        Some(lib)
    }

    /// Add `saved`, unless an identical one is already saved under that
    /// name; a different one with a taken name gets a new name. Returns
    /// whether it was added.
    pub fn add(&mut self, mut saved: Saved) -> bool {
        if let Some(have) = self.get(&saved.name) {
            if have.same_content(&saved.recipe, saved.per_line, &saved.vars) && have.input == saved.input {
                return false;
            }
            saved.name = self.unique_name(&saved.name);
        }
        self.items.push(saved);
        true
    }

    /// Import an exported bundle or a `.bbk` script. Returns how many
    /// recipes were added.
    pub fn import(&mut self, file_name: &str, text: &str, now: f64) -> Result<usize, String> {
        if is_bundle(text) {
            let other =
                Library::from_json(text).ok_or_else(|| format!("{file_name}: not a Byte Baker recipe bundle"))?;
            return Ok(other.items.into_iter().filter(|s| self.add(s.clone())).count());
        }
        Ok(usize::from(self.add(Saved::from_script(file_name, text, now)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(src: &str) -> Recipe {
        dsl::parse(src).unwrap()
    }

    fn lib_with(names: &[&str]) -> Library {
        let mut l = Library::default();
        for n in names {
            l.save(n, &recipe("trim"), false, vec![], None, 1.0).unwrap();
        }
        l
    }

    #[test]
    fn save_and_update_by_name() {
        let mut l = Library::default();
        assert_eq!(
            l.save("  dec  ", &recipe("from_base64"), true, vec![("k".into(), "v".into())], None, 1.0),
            Ok(false)
        );
        let s = l.get("dec").unwrap();
        assert_eq!(s.recipe, "from_base64\n");
        assert!(s.per_line);
        l.toggle_favourite("dec");
        assert_eq!(l.save("dec", &recipe("from_hex"), false, vec![], None, 2.0), Ok(true));
        let s = l.get("dec").unwrap();
        assert_eq!((s.recipe.as_str(), s.per_line, s.favourite, s.updated), ("from_hex\n", false, true, 2.0));
        assert_eq!(l.items.len(), 1);
        assert!(l.save("   ", &recipe("trim"), false, vec![], None, 3.0).is_err());
        assert!(l.save(&"x".repeat(101), &recipe("trim"), false, vec![], None, 3.0).is_err());
    }

    #[test]
    fn sorted_puts_favourites_first() {
        let mut l = lib_with(&["beta", "Alpha", "gamma", "delta"]);
        l.toggle_favourite("gamma");
        let names: Vec<&str> = l.sorted().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["gamma", "Alpha", "beta", "delta"]);
    }

    #[test]
    fn rename_duplicate_and_remove() {
        let mut l = lib_with(&["a", "b"]);
        assert!(l.rename("a", "b").is_err());
        assert!(l.rename("a", " ").is_err());
        assert_eq!(l.rename("a", "a"), Ok(()));
        assert_eq!(l.rename("a", " c "), Ok(()));
        assert!(l.get("c").is_some() && l.get("a").is_none());
        assert_eq!(l.duplicate("c", 5.0).as_deref(), Some("c copy"));
        assert_eq!(l.duplicate("c", 5.0).as_deref(), Some("c copy (2)"));
        assert_eq!(l.duplicate("nope", 5.0), None);
        l.remove("c copy");
        let names: Vec<&str> = l.sorted().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["b", "c", "c copy (2)"]);
    }

    #[test]
    fn json_round_trips_and_skips_bad_entries() {
        let mut l = lib_with(&["one"]);
        l.save("two", &recipe("if is_utf8 { upper } else { to_hex }"), true, vec![("n".into(), "1".into())], None, 7.0)
            .unwrap();
        l.toggle_favourite("two");
        assert_eq!(Library::from_json(&l.to_json()), Some(l.clone()));

        let bad = r#"{"recipes":[{"name":"ok","recipe":"trim"},{"name":"","recipe":"trim"},{"name":"broken","recipe":"if {"},{"recipe":"trim"},
            {"name":"vars","recipe":"trim","vars":[["good","1"],["bad name","2"]]}]}"#;
        let got = Library::from_json(bad).unwrap();
        let names: Vec<&str> = got.items.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["ok", "vars"]);
        assert_eq!(got.get("vars").unwrap().vars, [("good".to_string(), "1".to_string())]);
        assert_eq!(Library::from_json("not json"), None);
    }

    #[test]
    fn import_merges_bundles() {
        let mut theirs = lib_with(&["shared", "new"]);
        theirs.save("clash", &recipe("upper"), false, vec![], None, 1.0).unwrap();
        let mut mine = lib_with(&["shared", "clash"]);
        assert_eq!(mine.import("x.json", &theirs.to_json(), 9.0), Ok(2));
        let names: Vec<&str> = mine.sorted().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["clash", "clash (2)", "new", "shared"]);
        assert_eq!(mine.get("clash (2)").unwrap().recipe, "upper\n");
        // Importing again adds nothing new.
        assert_eq!(mine.import("x.json", &theirs.to_json(), 9.0), Ok(1));
        assert!(mine.import("x.json", "{\"nope\":1}", 9.0).is_err());
    }

    #[test]
    fn scripts_export_and_import() {
        let mut l = Library::default();
        l.save("Find errors!", &recipe("upper"), true, vec![("host".into(), "a b".into())], None, 1.0).unwrap();
        let s = l.get("Find errors!").unwrap().clone();
        assert_eq!(s.file_name(), "Find-errors.bbk");
        let script = s.script();
        assert!(script.starts_with("#!/usr/bin/env -S bytebaker run --lines\n# var host=a b\n"), "{script}");

        let mut other = Library::default();
        assert_eq!(other.import("errors.bbk", &script, 2.0), Ok(1));
        let got = other.get("errors").unwrap();
        assert!(got.same_content(&s.recipe, true, &s.vars));
        assert!(other.import("bad.bbk", "if {", 2.0).unwrap_err().starts_with("bad.bbk: "));
        assert_eq!(other.import(".bbk", "trim", 2.0), Ok(1));
        assert!(other.get("Imported recipe").is_some());
    }

    #[test]
    fn example_inputs_are_kept() {
        let mut l = Library::default();
        l.save("a", &recipe("upper"), true, vec![], Some("x\ny".into()), 1.0).unwrap();
        // Updating without a new example keeps the old one.
        l.save("a", &recipe("lower"), true, vec![], None, 2.0).unwrap();
        let s = l.get("a").unwrap().clone();
        assert_eq!(s.input.as_deref(), Some("x\ny"));
        assert!(s.script().contains("\n# input: \"x\\ny\"\nlower"), "{}", s.script());
        assert_eq!(Library::from_json(&l.to_json()), Some(l.clone()));
        // The same script again adds nothing; another example is a different recipe.
        assert_eq!(l.import("a.bbk", &s.script(), 3.0), Ok(0));
        assert_eq!(l.import("a.bbk", &s.script().replace("x\\ny", "z"), 3.0), Ok(1));
        assert_eq!(l.get("a (2)").unwrap().input.as_deref(), Some("z"));
        // A comment that only looks like an example doesn't stop an import.
        assert_eq!(l.import("c.bbk", "# input: \"names\" or ids\nupper\n", 3.0), Ok(1));
        assert_eq!(l.get("c").unwrap().input, None);
    }

    #[test]
    fn summary_and_matching() {
        let mut l = Library::default();
        let src = "# comment\ntrim\nif is_utf8 {\n  upper\n} else {\n  to_hex\n}\n";
        l.save("s", &recipe(src), false, vec![], None, 1.0).unwrap();
        let s = l.get("s").unwrap();
        assert!(s.summary().starts_with("trim | if is_utf8 { | upper"), "{}", s.summary());
        let printed = dsl::print(&recipe(src));
        assert_eq!(l.find_content(&printed, false, &[]).map(|s| s.name.as_str()), Some("s"));
        assert!(l.find_content(&printed, true, &[]).is_none());
        let long = Saved { recipe: "trim\n".repeat(40), ..s.clone() };
        assert_eq!(long.summary().chars().count(), 90);
    }

    #[test]
    fn bundles_report_what_they_skip() {
        let text = r#"{"recipes":[{"name":"ok","recipe":"trim"},{"name":" ","recipe":"trim"},{"name":"broken","recipe":"if {"},{"name":"bare"}]}"#;
        let (ok, skipped) = parse_bundle(text).unwrap();
        assert_eq!(ok.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["ok"]);
        assert_eq!(skipped.len(), 3);
        assert!(skipped[0].starts_with("recipe 1: no usable name"), "{skipped:?}");
        assert!(skipped[1].starts_with("recipe 2: \"broken\" doesn't parse"), "{skipped:?}");
        assert_eq!(skipped[2], "recipe 3: \"bare\" has no recipe; skipped");
        assert!(parse_bundle("{").unwrap_err().starts_with("not valid JSON"));
        assert!(parse_bundle("{}").unwrap_err().contains("no \"recipes\" list"));
        assert!(is_bundle("  {}") && !is_bundle("upper"));
    }

    #[test]
    fn summary_cuts_to_length() {
        assert_eq!(summary("# c\nupper\n\ntrim\n", 70), "upper | trim");
        assert_eq!(summary("upper | trim", 5), "uppe…");
        assert_eq!(summary("upper", 0), "…");
    }
}
