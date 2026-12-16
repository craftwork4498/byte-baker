#!/usr/bin/env -S bb run --lines
# Print two columns, swapped.
# shell: awk '{print $3, $1}' access.log
# input: access.log
fields | format("{2} {0}")
