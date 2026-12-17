#!/usr/bin/env -S bb run --lines
# Sum a column.
# shell: awk '{s += $10} END {print s}' access.log
# input: access.log
fields | get("9")
collect
sum
