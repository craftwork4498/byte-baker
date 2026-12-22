# Benchmarks

`bytebaker` against the shell pipelines it replaces, on generated web server
logs. Each task is timed as the pipeline and as the recipe with
`bytebaker run`, on one thread and on all cores. Every variant must print the
same as the pipeline, or the run fails. Programs from `bytebaker build` run the
same engine as `bytebaker run`, at the same speed, so they aren't timed.

The tasks are the `.bbk` files in
[`bench/recipes`](https://github.com/craftwork4498/byte-baker/tree/main/bench/recipes);
each one's header gives its shell pipeline. Run them yourself with
`mise run bench` (or `mise run bench -- grep top-ips` for some), and
regenerate this page with `mise run bench:docs`.

Last run: 2026-12-21.

- Data: 1000000 log lines (95M), 5 runs per command
- Machine: 12 CPUs, AMD Ryzen 5 7640U w/ Radeon 760M Graphics
- bytebaker 0.3.2

Mean wall-clock time. The last column compares the fastest bytebaker variant with the shell.
The pipeline run as a script is within a few milliseconds of the pipeline itself, so
that column is left out (`target/bench/results/*.json` has it).

| task | shell | run, 1 thread | run, all cores | vs shell |
|------|-----:|-----:|-----:|-----:|
| awk-columns | 0.21 s | 0.61 s | 0.12 s | 1.7× faster |
| awk-filter | 0.26 s | 0.62 s | 0.13 s | 2× faster |
| awk-sum | 0.28 s | 0.54 s | 0.15 s | 1.8× faster |
| dedupe | 0.48 s | 0.74 s | 0.3 s | 1.6× faster |
| grep | 93 ms | 0.51 s | 0.12 s | 1.2× slower |
| grep-only | 0.42 s | 0.47 s | 0.11 s | 3.9× faster |
| grep-regex | 90 ms | 0.35 s | 0.11 s | 1.3× slower |
| jq-select | 1.71 s | 1.37 s | 0.23 s | 7.4× faster |
| pipe-bytes-per-status | 0.32 s | 0.62 s | 0.23 s | 1.4× faster |
| pipe-distinct-error-users | 0.38 s | 0.48 s | 0.14 s | 2.7× faster |
| pipe-first-errors | 2.3 ms | 3.4 ms | 6.1 ms | 1.5× slower |
| pipe-get-rewrite | 98 ms | 0.7 s | 0.13 s | 1.4× slower |
| pipe-hash-posts | 1.82 s | 0.56 s | 0.56 s | 3.3× faster |
| pipe-jq-status-counts | 1.73 s | 1.47 s | 0.26 s | 6.6× faster |
| pipe-templates | 5.63 s | 1.6 s | 0.31 s | 18.3× faster |
| pipe-top-error-ips | 0.16 s | 0.51 s | 0.13 s | 1.3× faster |
| sed | 0.32 s | 0.31 s | 0.11 s | 2.9× faster |
| sed-regex | 3.58 s | 1.44 s | 0.23 s | 15.3× faster |
| sha256-files | 39 ms | 38 ms | 16 ms | 2.5× faster |
| sort-numeric | 2.51 s | 1.38 s | 0.77 s | 3.2× faster |
| top-ips | 0.92 s | 0.57 s | 0.16 s | 5.7× faster |
| upper | 74 ms | 0.36 s | 0.14 s | 1.9× slower |
| zcat-count | 0.28 s | 0.2 s | 63 ms | 4.4× faster |
| zgrep-hash-ips | 6.42 s | 1.01 s | 0.26 s | 25.1× faster |

Peak memory (resident set):

| task | shell | run, 1 thread | run, all cores |
|------|-----:|-----:|-----:|
| awk-columns | 5 MB | 13 MB | 71 MB |
| awk-filter | 5 MB | 13 MB | 49 MB |
| awk-sum | 5 MB | 83 MB | 135 MB |
| dedupe | 34 MB | 87 MB | 139 MB |
| grep | 4 MB | 13 MB | 39 MB |
| grep-only | 4 MB | 13 MB | 42 MB |
| grep-regex | 4 MB | 14 MB | 40 MB |
| jq-select | 4 MB | 13 MB | 39 MB |
| pipe-bytes-per-status | 5 MB | 121 MB | 189 MB |
| pipe-distinct-error-users | 9 MB | 38 MB | 70 MB |
| pipe-first-errors | 5 MB | 13 MB | 42 MB |
| pipe-get-rewrite | 5 MB | 13 MB | 39 MB |
| pipe-hash-posts | 5 MB | 197 MB | 197 MB |
| pipe-jq-status-counts | 9 MB | 25 MB | 69 MB |
| pipe-templates | 12 MB | 152 MB | 212 MB |
| pipe-top-error-ips | 7 MB | 17 MB | 63 MB |
| sed | 4 MB | 13 MB | 51 MB |
| sed-regex | 4 MB | 13 MB | 114 MB |
| sha256-files | 4 MB | 13 MB | 25 MB |
| sort-numeric | 219 MB | 408 MB | 475 MB |
| top-ips | 9 MB | 77 MB | 139 MB |
| upper | 4 MB | 13 MB | 141 MB |
| zcat-count | 4 MB | 61 MB | 332 MB |
| zgrep-hash-ips | 11 MB | 162 MB | 369 MB |

Shell commands per task:

- awk-columns: `awk '{print $3, $1}' access.log`
- awk-filter: `awk '$9 >= 500 {print $7}' access.log`
- awk-sum: `awk '{s += $10} END {print s}' access.log`
- dedupe: `awk '!seen[$3]++ {print $3}' access.log`
- grep: `grep ' 500 ' access.log`
- grep-only: `grep -oE 'user[0-9]+' access.log`
- grep-regex: `grep -E 'user(1|2)[0-9]{3} ' access.log`
- jq-select: `jq -r 'select(.status >= 500) | .path' access.jsonl`
- pipe-bytes-per-status: `awk '{b[$9] += $10} END {for (s in b) print s, b[s]}' access.log | sort -n`
- pipe-distinct-error-users: `grep -E '" (500|503) ' access.log | awk '{print $3}' | sort -u | wc -l`
- pipe-first-errors: `grep ' 500 ' access.log | head -20 | awk '{print $4, $7}'`
- pipe-get-rewrite: `grep '"GET ' access.log | sed 's|HTTP/1.1|HTTP/2|' | awk '{print $1, $7, $8}' | tr a-z A-Z`
- pipe-hash-posts: `grep '"POST ' access.log | head -1000 | awk '{print $7}' | while read -r p; do printf '%s' "$p" | sha256sum | cut -d' ' -f1; done`
- pipe-jq-status-counts: `jq -r 'select(.method == "POST") | .status' access.jsonl | sort | uniq -c | sort -rn | sed -E 's/^ *//'`
- pipe-templates: `sed -E 's/[0-9]+/N/g' access.log | sort | uniq -c | sort -rn | sed -E 's/^ *//'`
- pipe-top-error-ips: `grep ' 500 ' access.log | awk '{print $1}' | sort | uniq -c | sort -rn | head -5 | awk '{print $1, $2}'`
- sed: `sed 's|HTTP/1.1|HTTP/2|g' access.log`
- sed-regex: `sed -E 's/[0-9]+/N/g' access.log`
- sha256-files: `sha256sum files/*`
- sort-numeric: `sort -s -t' ' -k10,10n access.log`
- top-ips: `awk '{print $1}' access.log | sort | uniq -c | sort -rn | head -10 | awk '{print $1, $2}'`
- upper: `tr a-z A-Z < access.log`
- zcat-count: `zcat logs/*.gz | wc -l`
- zgrep-hash-ips: `zgrep -ohE '\b[0-9]{1,3}(\.[0-9]{1,3}){3}\b' logs/*.gz | perl -MDigest::SHA=sha1_hex -nle 'print sha1_hex($_)' | sort | uniq -c | awk '{print $1, $2}'`
