# Coming from grep, sed, awk and xargs

Many shell pipelines translate directly into a recipe. The recipe version
handles multiple files, gzip, JSON and bytes without extra tools, runs
records in parallel, and can be built and tested in the web UI first.

{{#include ../../DESIGN.md:shell_idioms}}

## Worked example: SSH login attempts

The classic pipeline for "which usernames are attackers trying?" is:

```sh
{ cat /var/log/auth.log; zcat /var/log/auth.log.*.gz; } \
  | grep -E 'sshd(-session)?\[[0-9]+\]: Failed \S+ for ' \
  | sed -E 's/^.*Failed \S+ for (invalid user (\S*)|(\S+)) from .*$/\2\3/' \
  | sort | uniq -c | sort -rn
```

As a recipe ([`examples/ssh-usernames.bbk`](examples.md#ssh-login-attempts)):

```bbk
{{#include ../../../examples/ssh-usernames.bbk}}
```

```sh
$ ./examples/ssh-usernames.bbk /var/log/auth.log*
3	root
2	admin (invalid user)
1	oracle (invalid user)
1	git
```

How it works:

- `--slurp` (in the shebang) collects every input file into one list, so
  counts cover all the files together.
- `unzip` and `untar` give a list of entries, each a map with `name`,
  `type`, `data`, `modified` and so on, so `unzip | map { get("name") }`
  is `unzip -Z1`, and `gunzip | untar | filter (get("name") | ends_with(".log"))
  | map { get("data") | sha256 }` hashes the logs in a `.tar.gz`. `zip` and
  `tar` take the same lists back.
- `try { gunzip }` decompresses rotated `.gz` logs. For plain files the
  error is caught and the file passes through unchanged.
- `decode_text(lossy=true)` tolerates odd bytes, since attackers do send
  non-UTF-8 usernames.
- Inside `map`, `where` drops lines that aren't failed logins, and since
  dropped items are removed from the list, `map` filters too.
- `frequencies` does what `sort | uniq -c | sort -rn` does.

## State from one record to the next

Running totals, sed-style ranges, `uniq` and awk's `!seen[$0]++` use the
State operations (in the table above). A recipe with any of them runs its
records one at a time, in input order, so the state is always up to date.
To work on all records at once, put a `collect` step where awk would start
its `END` block; totals kept with `acc_add` can be read there with
`acc_get`. To finish early, use `-m N` (stop after N outputs, like `head` or
`grep -m`) or the `stop` op (like sed's `q`); either way bytebaker stops reading its
input, so it works on endless streams such as `tail -f`.
