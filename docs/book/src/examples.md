# Examples

These recipes are in the repository's `examples/` directory. Each is an
executable script (`chmod +x`, with `bytebaker` on your `PATH`).

The `# expect:` lines are [tests](cli.md#testing-recipes), run with
`bytebaker check --test`.

## Decode base64 blobs

```bbk
{{#include ../../../examples/decode.bbk}}
```

## SSH login attempts

Explained step by step in [Coming from grep, sed, awk and xargs](shell-idioms.md#worked-example-ssh-login-attempts).

```bbk
{{#include ../../../examples/ssh-usernames.bbk}}
```

## Indicators in a report

```bbk
{{#include ../../../examples/iocs.bbk}}
```

## Pseudonymise addresses in a log

`replace` with a block [runs steps on each match](dsl.md#working-on-part-of-the-text).

```bbk
{{#include ../../../examples/pseudonymise.bbk}}
```

## Grep for errors with file and line

```bbk
{{#include ../../../examples/grep-errors.bbk}}
```

## Have I Been Pwned password check

A port of [mokytis/passcheck](https://github.com/mokytis/passcheck). It shows
variables as arguments (`equals($tail)`), `-v` options, and dropping
records that aren't found.

```bbk
{{#include ../../../examples/passcheck.bbk}}
```

## DNS summary per domain

```bbk
{{#include ../../../examples/dns.bbk}}
```

## HTTP status per URL

```bbk
{{#include ../../../examples/http-status.bbk}}
```

## Decrypt `openssl enc` output

```bbk
{{#include ../../../examples/openssl-decrypt.bbk}}
```

## Email attachments

```bbk
{{#include ../../../examples/eml-attachments.bbk}}
```

## File fingerprints

```bbk
{{#include ../../../examples/hashes.bbk}}
```
