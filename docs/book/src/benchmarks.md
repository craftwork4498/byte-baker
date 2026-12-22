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

Last run: 2026-12-22.

- Data: 1000000 log lines (95M), 5 runs per command
- Machine: 12 CPUs, AMD Ryzen 5 7640U w/ Radeon 760M Graphics
- bytebaker 0.3.2

Mean wall-clock time. The last column compares the fastest bytebaker variant with the shell.
The pipeline run as a script is within a few milliseconds of the pipeline itself, so
that column is left out (`target/bench/results/*.json` has it).

| task | shell | run, 1 thread | run, all cores | vs shell |
|------|-----:|-----:|-----:|-----:|
| awk-columns | 0.21 s | 0.22 s | 0.1 s | 2× faster |
| awk-filter | 0.24 s | 0.32 s | 0.11 s | 2.2× faster |
| awk-sum | 0.26 s | 0.19 s | 0.13 s | 2× faster |
| dedupe | 0.51 s | 0.36 s | 0.32 s | 1.6× faster |
| grep | 94 ms | 38 ms | 35 ms | 2.7× faster |
| grep-only | 0.41 s | 0.35 s | 0.11 s | 3.7× faster |
| grep-regex | 88 ms | 50 ms | 47 ms | 1.9× faster |
| jq-select | 1.59 s | 1.17 s | 0.2 s | 8× faster |
| pipe-bytes-per-status | 0.3 s | 0.44 s | 0.23 s | 1.3× faster |
| pipe-distinct-error-users | 0.33 s | 0.13 s | 94 ms | 3.5× faster |
| pipe-first-errors | 1.8 ms | 2.4 ms | 4.7 ms | 1.4× slower |
| pipe-get-rewrite | 92 ms | 0.14 s | 58 ms | 1.6× faster |
| pipe-hash-posts | 1.38 s | 0.25 s | 0.25 s | 5.6× faster |
| pipe-jq-status-counts | 1.62 s | 1.27 s | 0.23 s | 7.1× faster |
| pipe-templates | 5.46 s | 1.43 s | 0.3 s | 18.5× faster |
| pipe-top-error-ips | 0.15 s | 53 ms | 39 ms | 3.9× faster |
| sed | 0.3 s | 0.23 s | 0.11 s | 2.8× faster |
| sed-regex | 3.36 s | 1.28 s | 0.22 s | 15.6× faster |
| sha256-files | 35 ms | 40 ms | 15 ms | 2.4× faster |
| sort-numeric | 2.34 s | 1.6 s | 1.08 s | 2.2× faster |
| top-ips | 0.83 s | 0.18 s | 0.15 s | 5.7× faster |
| upper | 74 ms | 0.14 s | 96 ms | 1.3× slower |
| zcat-count | 0.16 s | 0.23 s | 65 ms | 2.4× faster |
| zgrep-hash-ips | 5.72 s | 1.03 s | 0.31 s | 18.7× faster |

Peak memory (resident set):

| task | shell | run, 1 thread | run, all cores |
|------|-----:|-----:|-----:|
| awk-columns | 5 MB | 13 MB | 35 MB |
| awk-filter | 5 MB | 13 MB | 45 MB |
| awk-sum | 5 MB | 83 MB | 135 MB |
| dedupe | 34 MB | 87 MB | 135 MB |
| grep | 4 MB | 13 MB | 73 MB |
| grep-only | 4 MB | 14 MB | 38 MB |
| grep-regex | 4 MB | 13 MB | 78 MB |
| jq-select | 4 MB | 13 MB | 40 MB |
| pipe-bytes-per-status | 5 MB | 121 MB | 183 MB |
| pipe-distinct-error-users | 9 MB | 38 MB | 80 MB |
| pipe-first-errors | 5 MB | 13 MB | 27 MB |
| pipe-get-rewrite | 5 MB | 13 MB | 45 MB |
| pipe-hash-posts | 5 MB | 197 MB | 198 MB |
| pipe-jq-status-counts | 9 MB | 25 MB | 70 MB |
| pipe-templates | 12 MB | 152 MB | 224 MB |
| pipe-top-error-ips | 7 MB | 23 MB | 58 MB |
| sed | 4 MB | 13 MB | 49 MB |
| sed-regex | 4 MB | 13 MB | 114 MB |
| sha256-files | 4 MB | 13 MB | 27 MB |
| sort-numeric | 219 MB | 401 MB | 458 MB |
| top-ips | 9 MB | 75 MB | 130 MB |
| upper | 4 MB | 13 MB | 69 MB |
| zcat-count | 4 MB | 61 MB | 328 MB |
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
