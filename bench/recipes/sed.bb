#!/usr/bin/env -S bb run --lines
# Replace a fixed string on every line.
# shell: sed 's|HTTP/1.1|HTTP/2|g' access.log
# input: access.log
replace("HTTP/1.1", with="HTTP/2", regex=false)
