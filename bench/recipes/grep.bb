#!/usr/bin/env -S bb run --lines
# Keep lines containing a fixed string.
# shell: grep ' 500 ' access.log
# input: access.log
where contains(" 500 ")
