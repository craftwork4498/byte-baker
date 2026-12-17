#!/usr/bin/env -S bb run --lines
# Status counts for POST requests in JSON Lines: jq | sort | uniq -c | sort.
# shell: jq -r 'select(.method == "POST") | .status' access.jsonl | sort | uniq -c | sort -rn | sed -E 's/^ *//'
# input: access.jsonl
# compare: sorted
where jq(".method == \"POST\"")
jq(".status")
collect
frequencies
map { format("{count} {value}") }
