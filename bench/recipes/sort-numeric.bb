#!/usr/bin/env -S bb run --lines
# Sort lines numerically by a column (stable).
# shell: sort -s -t' ' -k10,10n access.log
# input: access.log
fields
collect
sort(numeric=true, by="9")
map { join(" ") }
