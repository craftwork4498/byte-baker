#!/usr/bin/env -S bb run --slurp --lines
# The five IPs with the most 500 errors: grep | awk | sort | uniq -c | sort | head.
# shell: grep ' 500 ' access.log | awk '{print $1}' | sort | uniq -c | sort -rn | head -5 | awk '{print $1, $2}'
# input: access.log
# compare: sorted
filter contains(" 500 ")
map { fields | get("0") }
frequencies
slice(0, 5)
map { format("{count} {value}") }
