#!/usr/bin/env -S bb run --slurp --lines
# The ten most common values of a column, with counts.
# shell: awk '{print $1}' access.log | sort | uniq -c | sort -rn | head -10 | awk '{print $1, $2}'
# input: access.log
# compare: sorted
map { fields | get("0") }
frequencies
slice(0, 10)
map { format("{count} {value}") }
