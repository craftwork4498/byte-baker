# YAML reference checks

`check_pyyaml.py` makes 300 random documents full of awkward strings (`yes`,
`1_000`, `a: b`, `#`, leading spaces, newlines, control characters,
Unicode), plus integers, floats, booleans, nulls and nesting. It checks:

- `yaml_format` writes YAML that PyYAML reads back as the same data, for
  every document. PyYAML follows YAML 1.1, so this shows the output is safe
  for older readers too.
- `yaml_parse` reads what PyYAML writes, in block, flow and mixed style. Documents
  are skipped when they hold strings that YAML 1.1 and the YAML 1.2 core
  schema read differently (`1e3`, `07778`, U+2028), because PyYAML may write
  those unquoted.

```sh
cargo build -p byte-baker
python3 crates/bb-core/src/ops/testdata/yaml/check_pyyaml.py "$PWD/target/debug/bytebaker"
```
