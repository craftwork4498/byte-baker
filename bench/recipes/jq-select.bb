#!/usr/bin/env -S bb run --lines
# Filter JSON Lines and print a field.
# shell: jq -r 'select(.status >= 500) | .path' access.jsonl
# input: access.jsonl
where jq(".status >= 500")
jq(".path")
