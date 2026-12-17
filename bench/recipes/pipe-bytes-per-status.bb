#!/usr/bin/env -S bb run --lines
# Total bytes per status code: awk aggregation | sort -n.
# shell: awk '{b[$9] += $10} END {for (s in b) print s, b[s]}' access.log | sort -n
# input: access.log
fields | slice(8, 10)
collect
aggregate(by="0", value="1", using="sum")
sort(by="key", numeric=true)
map { format("{key} {value}") }
