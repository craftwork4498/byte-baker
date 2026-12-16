#!/usr/bin/env -S bb run --lines
# Print a column for rows where another column passes a numeric test.
# shell: awk '$9 >= 500 {print $7}' access.log
# input: access.log
fields
where (get("8") | compare(">=", 500))
get("6")
