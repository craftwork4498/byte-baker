#!/usr/bin/env -S bb run --lines
# Replace every run of digits.
# shell: sed -E 's/[0-9]+/N/g' access.log
# input: access.log
replace(r"[0-9]+", with="N")
