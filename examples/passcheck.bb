#!/usr/bin/env -S bb run --lines -j 20
# Check passwords (one per line on stdin) against haveibeenpwned.com/passwords.
# Port of github.com/mokytis/passcheck. Prints each pwned password; with
# `-v show_count=1` prints `password:count` (the Go version's -c).
#
#   cat passwords.txt | ./examples/passcheck.bb
#   cat passwords.txt | ./examples/passcheck.bb -v show_count=1
#
# Only the first 5 hex characters of each SHA-1 leave the machine (k-anonymity).
save("password")
sha1
upper
save("hash")
substring(start=5)
save("tail")
$hash
substring(end=5)
http_get(url="https://api.pwnedpasswords.com/range/{}")
# Response lines look like `TAIL:COUNT`; keep the count for our tail.
lines
map {
  split(":")
  where (first | equals($tail))
  nth(1)
}
# Not found: drop the record (the Go version prints nothing).
where count
first
save("count")
if load("show_count", default="") {
  format("{$password}:{$count}")
} else {
  $password
}
