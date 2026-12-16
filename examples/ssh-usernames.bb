#!/usr/bin/env -S bb run --slurp
# Count failed SSH login attempts per username, most attempted first.
# Reads plain or gzipped (rotated) logs, or journalctl output on stdin:
#
#   ./examples/ssh-usernames.bb /var/log/auth.log*
#   journalctl -u ssh --no-pager | ./examples/ssh-usernames.bb
#
# Matches sshd lines such as:
#   sshd[812]: Failed password for root from 203.0.113.9 port 50122 ssh2
#   sshd-session[812]: Failed password for invalid user admin from 203.0.113.9 port 50124 ssh2

# --slurp gives a list with one item per input file.
map {
  try { gunzip }
  decode_text(lossy=true)
  lines
}
flatten
map {
  where matches(r"sshd(-session)?\[\d+\]: Failed \S+ for ")
  if contains("for invalid user ") {
    replace(r"^.*Failed \S+ for invalid user (\S*) from .*$", with="$1 (invalid user)")
  } else {
    replace(r"^.*Failed \S+ for (\S+) from .*$", with="$1")
  }
}
frequencies
map { format("{count}\t{value}") }
