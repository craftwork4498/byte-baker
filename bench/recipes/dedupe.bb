#!/usr/bin/env -S bb run --lines
# Distinct values of a column, in first-seen order.
# shell: awk '!seen[$3]++ {print $3}' access.log
# input: access.log
fields | get("2")
collect
unique
