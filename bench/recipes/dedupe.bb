#!/usr/bin/env -S bb run --slurp --lines
# Distinct values of a column, in first-seen order.
# shell: awk '!seen[$3]++ {print $3}' access.log
# input: access.log
map { fields | get("2") }
unique
