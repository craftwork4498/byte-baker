#!/usr/bin/env -S bb run --slurp --lines
# Total bytes per status code: awk aggregation | sort -n.
# shell: awk '{b[$9] += $10} END {for (s in b) print s, b[s]}' access.log | sort -n
# input: access.log
map { fields }
aggregate(by="8", value="9", using="sum")
sort(by="key", numeric=true)
map { format("{key} {value}") }
