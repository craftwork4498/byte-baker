#!/usr/bin/env -S bb run --lines
# Rewrite GET requests: grep | sed | awk | tr, streamed line by line.
# shell: grep '"GET ' access.log | sed 's|HTTP/1.1|HTTP/2|' | awk '{print $1, $7, $8}' | tr a-z A-Z
# input: access.log
where contains("\"GET ")
replace("HTTP/1.1", with="HTTP/2", regex=false, all=false)
fields
format("{0} {6} {7}")
upper
