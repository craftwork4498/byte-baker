#!/usr/bin/env -S bb run --lines
# Keep lines matching a regex.
# shell: grep -E 'user(1|2)[0-9]{3} ' access.log
# input: access.log
where matches(r"user(1|2)[0-9]{3} ")
