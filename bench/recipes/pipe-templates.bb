#!/usr/bin/env -S bb run --slurp --lines
# Count log line shapes after masking numbers: sed | sort | uniq -c | sort.
# shell: sed -E 's/[0-9]+/N/g' access.log | sort | uniq -c | sort -rn | sed -E 's/^ *//'
# input: access.log
# compare: sorted
map { replace(r"[0-9]+", with="N") }
frequencies
map { format("{count} {value}") }
