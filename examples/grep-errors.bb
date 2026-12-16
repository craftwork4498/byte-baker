#!/usr/bin/env -S bb run
# grep -Hn for error/fatal lines, case-insensitive:
#   ./examples/grep-errors.bb --lines *.log
where matches("(?i)\\b(error|fatal)\\b")
format("{$file}:{$line}: {}")
