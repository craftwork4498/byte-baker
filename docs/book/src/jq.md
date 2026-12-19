# jq filters

The `jq` operation runs a [jq](https://jqlang.org)-style filter, so you can
pull data out of JSON without chaining many `get` and `map` steps:

```bbk
jq(".users[] | select(.age > 30) | {name, email}")
```

JSON text input is parsed first. Values that are already structured (from
`json_parse` or `http_request`, for example) are used as they are.

## Results

A jq filter can produce any number of results:

| Results | `jq` returns |
|---------|--------------|
| one | that value |
| several | a list (which `bytebaker` prints one item per line, like `jq -r`) |
| none | `null` |

Pass `all=true` to always get a list.

Because no results gives `null`, and `null` is false, `where jq(...)` keeps
only the records the filter matches. Over JSON Lines:

```sh
bytebaker run -l -e 'where jq(r#".level == "error""#) | jq(r#""\(.host): \(.msg)""#)' app.jsonl
```

Text results print without quotes, and maps and lists print as JSON. Add
`| json_stringify` to get JSON for everything.

Filters often contain double quotes. Write them as `r#"..."#` raw strings
(no escapes, ends at `"#`) rather than escaping every `"`.

## Variables

The record's recipe variables are visible in the filter when jq doesn't bind the
same name: `$file`, `$name`, `$line`, `$index`, `-v name=value` and values
stored with `save`.

```sh
bytebaker run -l -e 'jq("{file: $name, line: $line, id}") | json_stringify' *.jsonl
```

`$ENV` and `env` are deliberately not available, so a recipe from someone
else can't read your environment variables (and send them to a server with
`http_request`).

## What's supported

| Feature | Examples |
|---------|----------|
| Paths | `.a.b`, `."key with spaces"`, `.[0]`, `.[-1]`, `.[2:4]`, `.[]`, `..`, `.a?` |
| Pipes and multiple outputs | `.a \| length`, `.a, .b` |
| Construction | `[.[] \| .id]`, `{name, id: .user_id}`, `{(.k): .v}` |
| Strings | `"\(.host):\(.port)"`, `@csv`, `@tsv`, `@json`, `@base64`, `@base64d`, `@uri`, `@urid`, `@html`, `@sh`, `@base32`, `@base32d`, `@text` |
| Arithmetic and comparison | `+ - * / %`, `== != < <= > >=` (objects merge with `+` and deep-merge with `*`) |
| Logic | `and`, `or`, `not`, `//` (alternative) |
| Conditionals and errors | `if ... then ... elif ... else ... end`, `try ... catch ...`, `error(msg)` |
| Variables | `. as $x \| ...`, destructuring `. as [$a, $b]` and `. as {name: $n}` |
| Reduction | `reduce .[] as $x (0; . + $x)`, `foreach`, `limit`, `first(f)`, `until`, `range` |
| Assignment | `.a = 1`, `.a \|= . + 1`, `.n += 1`, `.x //= "default"`, `del(.a, .b)` |

Builtins:

- **Collections:** `length`, `keys`, `has`, `in`, `map`, `map_values`, `select`, `empty`, `add`, `any`, `all`, `flatten`, `sort`, `sort_by`, `group_by`, `unique`, `unique_by`, `min`, `max`, `min_by`, `max_by`, `reverse`, `first`, `last`, `nth`, `limit`, `skip`, `index`, `rindex`, `indices`, `IN`, `contains`, `inside`, `to_entries`, `from_entries`, `with_entries`, `toarray`
- **Paths:** `paths`, `leaf_paths`, `path`, `getpath`, `setpath`, `delpaths`, `del`, `pick`, `recurse`, `walk`
- **Strings:** `ascii_downcase`, `ascii_upcase`, `ltrimstr`, `rtrimstr`, `trimstr`, `trim`, `ltrim`, `rtrim`, `startswith`, `endswith`, `split`, `join`, `explode`, `implode`, `tostring`, `tonumber`, `tojson`, `fromjson`, `utf8bytelength`
- **Regular expressions:** `test`, `capture`, `scan`, `split/2`, `splits`, `sub`, `gsub`. They take flags as an optional last argument: `g` (global), `i` (case-insensitive), `x` (extended), `s`, `m`. The syntax is Rust's `regex` crate, which matches Oniguruma for common patterns but has no look-around or back-references.
- **Types:** `type`, `arrays`, `objects`, `iterables`, `booleans`, `numbers`, `strings`, `nulls`, `scalars`, `values`, `isempty`
- **Math:** `floor`, `ceil`, `round`, `sqrt`, `abs`, `pow`, `log`, `exp`

## Differences from jq

- **Key order.** Maps in bytebaker are ordered by key, so object keys always come out
  sorted, as with `jq -S`. Results that depend on insertion order (`keys_unsorted`,
  `to_entries`, `.[]` over an object) follow sorted order instead.
- **Not supported:** `def`, `label`/`break`, `input`/`inputs`, `$ENV`/`env`,
  `getpath` on streams, `tostream`, date functions, `limit`-style laziness (every
  expression is evaluated eagerly), SQL-style builtins and `$__loc__`.
- **Truthiness.** Inside a filter, jq's rules apply: only `false` and `null`
  are false. The value `jq` returns is then judged by Byte Baker's rules, where `0`
  and `""` are false too.
- **Bytes.** jq has no bytes type. Text or bytes given to `jq` directly
  are parsed as JSON. Bytes inside a list or map become a string if they
  are valid UTF-8, otherwise `{"bytes": "<base64>"}`, as in JSON output.

## Combining lists from a map

Several ways to turn `{"a": [1, 2], "b": [3]}` into `[1, 2, 3]`:

```bbk
jq("add")                # + concatenates lists
jq("[.[][]]")            # every item of every list
json_parse | values | flatten
```
