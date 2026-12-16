#!/usr/bin/env -S bb run --lines
# Print just the matching parts, one per line.
# shell: grep -oE 'user[0-9]+' access.log
# input: access.log
regex_extract(r"user[0-9]+")
