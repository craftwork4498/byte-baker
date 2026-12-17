#!/usr/bin/env -S bb run --slurp --lines
# Total bytes per status code: awk aggregation | sort -n.
# shell: awk '{b[$9] += $10} END {for (s in b) print s, b[s]}' access.log | sort -n
# input: access.log
map { fields }
group_by(by="8")
jq(r#"to_entries[] | "\(.key) \(.value | map(.[9] | tonumber) | add)""#)
