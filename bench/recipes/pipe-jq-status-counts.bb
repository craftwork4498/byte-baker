#!/usr/bin/env -S bb run --slurp --lines
# Status counts for POST requests in JSON Lines: jq | sort | uniq -c | sort.
# shell: jq -r 'select(.method == "POST") | .status' access.jsonl | sort | uniq -c | sort -rn | sed -E 's/^ *//'
# input: access.jsonl
# compare: sorted
filter jq(".method == \"POST\"")
map { jq(".status") }
frequencies
map { format("{count} {value}") }
