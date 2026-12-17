#!/usr/bin/env -S bb run --slurp --lines
# How many users saw a 5xx: grep -E | awk | sort -u | wc -l.
# shell: grep -E '" (500|503) ' access.log | awk '{print $3}' | sort -u | wc -l
# input: access.log
filter matches(r#"" (500|503) "#)
map { fields | get("2") }
unique
count
