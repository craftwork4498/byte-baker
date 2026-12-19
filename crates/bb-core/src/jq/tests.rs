use super::*;

/// Run `filter` on JSON `input`; outputs as compact JSON, one per line.
fn jq(filter: &str, input: &str) -> String {
    let v = Value::from_json(serde_json::from_str(input).unwrap());
    match run(filter, v, None) {
        Ok(out) => out.iter().map(value::to_json).collect::<Vec<_>>().join("\n"),
        Err(e) => format!("error: {e}"),
    }
}

#[track_caller]
fn check(filter: &str, input: &str, want: &str) {
    assert_eq!(jq(filter, input), want, "filter: {filter}");
}

#[test]
fn paths_and_iteration() {
    let doc = r#"{"a":{"b":[1,2,3]},"c":"x","d e":4}"#;
    check(".", "1", "1");
    check(".a.b", doc, "[1,2,3]");
    check(".a.b[0]", doc, "1");
    check(".a.b[-1]", doc, "3");
    check(".a.b[]", doc, "1\n2\n3");
    check(".a.b[1:]", doc, "[2,3]");
    check(".a.b[:-1]", doc, "[1,2]");
    check(r#"."d e""#, doc, "4");
    check(r#".["d e"]"#, doc, "4");
    check(".missing", doc, "null");
    check(".missing.deeper", doc, "null");
    check(".c.x", doc, "error: Cannot index string with \"x\"");
    check(".c.x?", doc, "");
    check(".[]?", "3", "");
    check(".c[1:]", r#"{"c":"hello"}"#, r#""ello""#);
    check("[..|numbers]", doc, "[1,2,3,4]");
    check(".a.b.[1]", doc, "2");
}

#[test]
fn combining_lists_from_a_map() {
    let doc = r#"{"a":[1,2],"b":[3],"c":[]}"#;
    check("add", doc, "[1,2,3]");
    check("[.[][]]", doc, "[1,2,3]");
    check("[.[]] | flatten", doc, "[1,2,3]");
    check("to_entries | map(.value | length)", doc, "[2,1,0]");
}

#[test]
fn construction() {
    let doc = r#"{"user":"ann","titles":["a","b"],"id":7}"#;
    check("{user, title: .titles[]}", doc, "{\"title\":\"a\",\"user\":\"ann\"}\n{\"title\":\"b\",\"user\":\"ann\"}");
    check("{(.user): .id}", doc, r#"{"ann":7}"#);
    check(r#"{"k-\(.id)": 1}"#, doc, r#"{"k-7":1}"#);
    check("[.titles[] | ascii_upcase]", doc, r#"["A","B"]"#);
    check("{$__x}", doc, "error: $__x is not defined");
    check(". as $d | {id: $d.id}", doc, r#"{"id":7}"#);
    check(r#""\(.user) has \(.titles | length) titles""#, doc, r#""ann has 2 titles""#);
    check("[1, 2] as [$a, $b] | $a + $b", "null", "3");
    check(". as {user: $u, $id} | [$u, $id]", doc, r#"["ann",7]"#);
}

#[test]
fn operators() {
    check("1 + 2 * 3", "null", "7");
    check("10 / 4", "null", "2.5");
    check("10 / 5", "null", "2");
    check("7 % 3", "null", "1");
    check("-(1 + 2)", "null", "-3");
    check(r#""a" + "b""#, "null", r#""ab""#);
    check("[1,2,3] - [2]", "null", "[1,3]");
    check(r#"{"a":1} + {"b":2}"#, "null", r#"{"a":1,"b":2}"#);
    check(r#"{"a":{"x":1}} * {"a":{"y":2}}"#, "null", r#"{"a":{"x":1,"y":2}}"#);
    check(r#""a,b" / ",""#, "null", r#"["a","b"]"#);
    check("null + 1", "null", "1");
    check("(1,2) + (10,20)", "null", "11\n12\n21\n22");
    check("1 / 0", "null", "error: 1 and 0 cannot be divided because the divisor is zero");
    check(r#"{} + 1"#, "null", "error: object ({}) and number (1) cannot be added");
    check("1 < 2, 2 <= 1, \"a\" < \"b\", null < false, [] > {}", "null", "true\nfalse\ntrue\ntrue\nfalse");
    check("1 == 1.0, [1] != [1]", "null", "true\nfalse");
    check("true and (false or true)", "null", "true");
    check("0 and true", "null", "true"); // only false and null are falsy in jq
    check(".a // \"default\"", "{}", r#""default""#);
    check("(false, null, 1) // 2", "null", "1");
    check("empty // 2", "null", "2");
    check("error(\"x\") // 2", "null", "2");
}

#[test]
fn control_flow() {
    check("if . > 2 then \"big\" elif . > 1 then \"mid\" else \"small\" end", "3", r#""big""#);
    check("if . > 2 then \"big\" elif . > 1 then \"mid\" else \"small\" end", "2", r#""mid""#);
    check("if . then 1 end", "false", "false");
    check("try error(\"boom\") catch .", "null", r#""boom""#);
    check("try error({a:1}) catch .a", "null", "1");
    check("[.[] | try tonumber catch \"bad\"]", r#"["1","x"]"#, r#"[1,"bad"]"#);
    check("[.[] | tonumber?]", r#"["1","x","2.5"]"#, "[1,2.5]");
    check("reduce .[] as $x (0; . + $x)", "[1,2,3]", "6");
    check("[foreach .[] as $x (0; . + $x)]", "[1,2,3]", "[1,3,6]");
    check("[foreach .[] as $x (0; . + $x; [$x, .])]", "[1,2]", "[[1,1],[2,3]]");
    check("[limit(2; .[])]", "[1,2,3]", "[1,2]");
    check("first(.[] | select(. > 1))", "[1,2,3]", "2");
    check("[range(3)], [range(1;3)], [range(0;10;4)]", "null", "[0,1,2]\n[1,2]\n[0,4,8]");
    check("until(. > 100; . * 2)", "1", "128");
    check("[recurse(if . < 3 then . + 1 else empty end)]", "0", "[0,1,2,3]");
}

#[test]
fn builtins() {
    check("length", r#""héllo""#, "5");
    check("[.[] | length]", r#"[[1,2],{"a":1},null,-3]"#, "[2,1,0,3]");
    check("keys", r#"{"b":1,"a":2}"#, r#"["a","b"]"#);
    check("has(\"a\"), has(\"z\")", r#"{"a":1}"#, "true\nfalse");
    check("map(. * 2)", "[1,2]", "[2,4]");
    check("map_values(. + 1)", r#"{"a":1}"#, r#"{"a":2}"#);
    check("map(select(.ok)) | length", r#"[{"ok":true},{"ok":false},{}]"#, "1");
    check("to_entries", r#"{"a":1}"#, r#"[{"key":"a","value":1}]"#);
    check("from_entries", r#"[{"name":"a","value":1},{"k":"b","v":2}]"#, r#"{"a":1,"b":2}"#);
    check("with_entries(.value += 1)", r#"{"a":1}"#, r#"{"a":2}"#);
    check("sort, sort_by(-.)", "[3,1,2]", "[1,2,3]\n[3,2,1]");
    check("group_by(.k) | map(length)", r#"[{"k":1},{"k":2},{"k":1}]"#, "[2,1]");
    check("unique_by(length)", r#"["a","bb","c"]"#, r#"["a","bb"]"#);
    check("unique, min, max", "[3,1,3]", "[1,3]\n1\n3");
    check("min_by(.n).n, max_by(.n).n", r#"[{"n":2},{"n":1},{"n":3}]"#, "1\n3");
    check("add", "[true,false]", "error: boolean (true) and boolean (false) cannot be added");
    check("any, all", "[true,false]", "true\nfalse");
    check("any(. > 2), all(. > 0)", "[1,2,3]", "true\ntrue");
    check("flatten, flatten(1)", "[1,[2,[3]]]", "[1,2,3]\n[1,2,[3]]");
    check("join(\"-\")", r#"["a",1,null,true]"#, r#""a-1--true""#);
    check("split(\", \")", r#""a, b""#, r#"["a","b"]"#);
    check("ascii_downcase, ascii_upcase", r#""aB""#, "\"ab\"\n\"AB\"");
    check(
        "ltrimstr(\"x\"), rtrimstr(\"z\"), startswith(\"x\"), endswith(\"q\")",
        r#""xyz""#,
        "\"yz\"\n\"xy\"\ntrue\nfalse",
    );
    check("tostring, tojson", "[1]", "\"[1]\"\n\"[1]\"");
    check("tonumber", r#""42""#, "42");
    check("fromjson.a", r#""{\"a\":5}""#, "5");
    check("type", "{}", r#""object""#);
    check("[.[] | numbers]", r#"[1,"a",null,2.5]"#, "[1,2.5]");
    check("contains({a: [\"x\"]})", r#"{"a":["xyz"],"b":1}"#, "true");
    check("index(\"b\"), rindex(\"b\")", r#""abcb""#, "1\n3");
    check("floor, ceil, round, sqrt", "2.25", "2\n3\n2\n1.5");
    check("reverse", "[1,2]", "[2,1]");
    check("first, last, nth(1)", "[1,2,3]", "1\n3\n2");
    check("isempty(empty), isempty(1)", "null", "true\nfalse");
    check("walk(if type == \"number\" then . + 1 else . end)", r#"{"a":[1,{"b":2}]}"#, r#"{"a":[2,{"b":3}]}"#);
    check("explode | implode", r#""hé""#, r#""hé""#);
    check("toarray", "1", "[1]");
    check("index(2), rindex(2), indices([1,2])", "[1,2,1,2]", "1\n3\n[0,2]");
    check("indices(\"a\")", r#""banana""#, "[1,3,5]");
    check(".[] | IN(2, 3)", "[1,2]", "false\ntrue");
    check("IN(.[]; 5, 1)", "[1,2]", "true");
    check("trimstr(\"x\")", r#""xax""#, r#""a""#);
    check("[skip(1; .[])]", "[1,2,3]", "[2,3]");
}

#[test]
fn regex_builtins() {
    check("test(\"b+\")", r#""abbc""#, "true");
    check("test(\"B\"; \"i\")", r#""abc""#, "true");
    check("capture(\"(?<user>\\\\w+)@(?<host>\\\\w+)\")", r#""ann@box""#, r#"{"host":"box","user":"ann"}"#);
    check("[scan(\"\\\\d+\")]", r#""a1b22""#, r#"["1","22"]"#);
    check("[scan(\"(\\\\w)(\\\\d)\")]", r#""a1b2""#, r#"[["a","1"],["b","2"]]"#);
    check("sub(\"o\"; \"0\"), gsub(\"o\"; \"0\")", r#""foo""#, "\"f0o\"\n\"f00\"");
    check("gsub(\"(?<c>[a-z])\"; \"<\\(.c)>\")", r#""ab1""#, r#""<a><b>1""#);
    check("split(\", *\"; null)", r#""a, b,c""#, r#"["a","b","c"]"#);
}

#[test]
fn assignment_and_paths() {
    let doc = r#"{"a":{"b":1},"l":[1,2,3]}"#;
    check(".a.b = 5", doc, r#"{"a":{"b":5},"l":[1,2,3]}"#);
    check(".a.b |= . + 1", doc, r#"{"a":{"b":2},"l":[1,2,3]}"#);
    check(".l[] *= 10", doc, r#"{"a":{"b":1},"l":[10,20,30]}"#);
    check(".new //= 9 | .new", doc, "9");
    check(".x.y = 1", "null", r#"{"x":{"y":1}}"#);
    check(".l[5] = 0 | .l", doc, "[1,2,3,null,null,0]");
    check("del(.a)", doc, r#"{"l":[1,2,3]}"#);
    check("del(.l[0, 2])", doc, r#"{"a":{"b":1},"l":[2]}"#);
    check("del(.l[] | select(. == 2))", doc, r#"{"a":{"b":1},"l":[1,3]}"#);
    check("[paths]", r#"{"a":[1]}"#, r#"[["a"],["a",0]]"#);
    check("[leaf_paths]", r#"{"a":[1]}"#, r#"[["a",0]]"#);
    check("path(.a[0].b)", "null", r#"["a",0,"b"]"#);
    check("[path(..)]", "[[1]]", "[[],[0],[0,0]]");
    check("getpath([\"a\",\"b\"])", doc, "1");
    check("setpath([\"a\",\"c\"]; 2) | .a", doc, r#"{"b":1,"c":2}"#);
    check("delpaths([[\"a\"]])", doc, r#"{"l":[1,2,3]}"#);
    check("pick(.a.b)", doc, r#"{"a":{"b":1}}"#);
    check("(.l[] | select(. > 1)) |= . * 100 | .l", doc, "[1,200,300]");
    check(".a |= empty", doc, r#"{"l":[1,2,3]}"#);
    check("map(1) = 2", "[1]", "error: Invalid path expression: map");
}

#[test]
fn formats() {
    check("@csv", r#"["a,b","c\"d",1,null,true]"#, r#""\"a,b\",\"c\"\"d\",1,,true""#);
    check("@tsv", r#"["a\tb",1]"#, r#""a\\tb\t1""#);
    check("@base64, (@base64 | @base64d)", r#""hi""#, "\"aGk=\"\n\"hi\"");
    check("@uri", r#""a b&c""#, r#""a%20b%26c""#);
    check("@urid", r#""a%20b%26c""#, r#""a b&c""#);
    check("@html", r#""<a href='x'>""#, r#""&lt;a href=&#39;x&#39;&gt;""#);
    check("@sh", r#"["it's", 1]"#, r#""'it'\\''s' 1""#);
    check("@json \"v=\\(.)\"", "[1]", r#""v=[1]""#);
    check("@text, @json", r#""x""#, "\"x\"\n\"\\\"x\\\"\"");
}

#[test]
fn syntax_errors_have_positions() {
    let e = |f: &str| compile(f).unwrap_err().to_string();
    assert!(e(".a | ").contains("unexpected end of filter (at column 6)"), "{}", e(".a | "));
    assert!(e("map(.a").contains("expected `)`"), "{}", e("map(.a"));
    assert!(e("frobnicate").contains("unknown function `frobnicate` (at column 1)"));
    assert!(e("map(1;2)").contains("map takes 1 argument(s), not 2"));
    assert!(e(".a\n| @nope").contains("unknown format `@nope` (at line 2, column 3)"), "{}", e(".a\n| @nope"));
    assert!(e("\"abc").contains("unterminated string"));
    assert!(e("def f: 1; f").contains("`def` is not supported"));
    assert!(e("{a: 1,}").contains("expected an object key"));
}

#[test]
fn deeply_nested_filter_parses_quickly() {
    let f = format!("{}1{}", "(".repeat(40), ")".repeat(40));
    check(&f, "null", "1");
}

#[test]
fn bb_variables_are_visible() {
    let env = Env::new([("file".to_owned(), Value::from("a.json"))]);
    let out = run("{f: $file, n: .n}", Value::from_json(serde_json::json!({"n": 1})), Some(&env)).unwrap();
    assert_eq!(value::to_json(&out[0]), r#"{"f":"a.json","n":1}"#);
}
