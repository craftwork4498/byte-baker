#!/usr/bin/env -S bb run --slurp --lines
# SHA-256 of the first 1000 POST paths: grep | head | awk | a sha256sum per line.
# shell: grep '"POST ' access.log | head -1000 | awk '{print $7}' | while read -r p; do printf '%s' "$p" | sha256sum | cut -d' ' -f1; done
# input: access.log
filter contains("\"POST ")
slice(0, 1000)
map { fields | get("6") | sha256 }
