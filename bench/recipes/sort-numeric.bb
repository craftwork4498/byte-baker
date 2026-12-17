#!/usr/bin/env -S bb run --lines
# Sort lines numerically by a column (stable).
# shell: sort -s -t' ' -k10,10n access.log
# input: access.log
# Keep each line with its sort key, sort by the key, then print the lines.
fork { branch {} branch { fields | get("9") } }
collect
sort(numeric=true, by="1")
map { get("0") }
