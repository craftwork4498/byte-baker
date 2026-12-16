#!/usr/bin/env -S bb run
# URL per line -> "<status> <url>"
trim
fork {
  branch { try { http_request(method="HEAD") | get("status") } catch { const("ERR") } }
  branch {}
}
join(" ")
