# Examples

These recipes are in the repository's `examples/` directory. Each is an
executable script (`chmod +x`, with `bb` on your `PATH`).

## Decode base64 blobs

```bb
{{#include ../../../examples/decode.bb}}
```

## SSH login attempts

Explained step by step in [Coming from grep, sed, awk and xargs](shell-idioms.md#worked-example-ssh-login-attempts).

```bb
{{#include ../../../examples/ssh-usernames.bb}}
```

## Grep for errors with file and line

```bb
{{#include ../../../examples/grep-errors.bb}}
```

## Have I Been Pwned password check

A port of [mokytis/passcheck](https://github.com/mokytis/passcheck). It shows
variables as arguments (`equals($tail)`), `-v` options, and dropping
records that aren't found.

```bb
{{#include ../../../examples/passcheck.bb}}
```

## DNS summary per domain

```bb
{{#include ../../../examples/dns.bb}}
```

## HTTP status per URL

```bb
{{#include ../../../examples/http-status.bb}}
```

## File fingerprints

```bb
{{#include ../../../examples/hashes.bb}}
```
