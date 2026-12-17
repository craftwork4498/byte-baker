#!/usr/bin/env -S bb run --lines -m 20
# The first 20 server errors, rewritten: grep | head | awk. -m stops reading
# after 20 outputs, like head closing the pipe.
# shell: grep ' 500 ' access.log | head -20 | awk '{print $4, $7}'
# input: access.log
where contains(" 500 ")
fields
format("{3} {6}")
