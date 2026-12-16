#!/usr/bin/env -S bb run
# Decode base64 blobs: pretty-print JSON, show text as-is, hexdump binary.
trim
from_base64
if is_utf8 {
  try {
    json_parse
    json_stringify(pretty=true)
  }
} else {
  to_hex(delimiter=" ")
}
