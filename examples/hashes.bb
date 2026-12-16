#!/usr/bin/env -S bb run
# Fingerprint files: bb run examples/hashes.bb --jsonl *.bin
fork {
  branch { md5 }
  branch { sha1 }
  branch { sha256 }
  branch { length }
  branch { entropy }
}
