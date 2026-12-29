# MIME reference checks

`check_python.py` builds 40 random messages with Python's `email` package
(multipart/alternative bodies in quoted-printable, base64 and 8bit, binary
attachments with non-ASCII file names, which Python writes as RFC 2231
parameters, and long encoded subjects). For each one it checks that
`mime_parse(flat=true)` gives the same parts, bodies and file names as
Python's parser, and that the subject decodes the same. It also checks that
Python decodes what `mime_encode` writes, and that `mime_decode` reads what
Python's `email.header.Header.encode()` writes.

```sh
cargo build -p byte-baker
python3 crates/bb-core/src/ops/testdata/mime/check_python.py "$PWD/target/debug/bytebaker"
```
