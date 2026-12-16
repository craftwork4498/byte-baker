#!/usr/bin/env -S bb run --slurp --lines
# Sum a column.
# shell: awk '{s += $10} END {print s}' access.log
# input: access.log
map { fields | get("9") }
sum
