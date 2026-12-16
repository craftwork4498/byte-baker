#!/usr/bin/env -S bb run
# One domain per line in, one JSON summary per line out:
#   ./examples/dns.bb --lines domains.txt
trim
fork {
  branch {}
  branch { try { dns_lookup } }
  branch { try { dns_lookup(type="MX") } }
  branch { try { dns_lookup(type="TXT") | filter starts_with("v=spf1") } }
}
json_stringify
