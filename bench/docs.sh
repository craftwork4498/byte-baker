#!/usr/bin/env bash
# Run every benchmark and write the results into the book:
# docs/book/src/benchmarks.md. Usage: bench/docs.sh (or: mise run bench:docs)
#
# Takes the same environment as run.sh. Commit the page with a note of the
# machine it ran on; numbers from different machines don't compare.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${BENCH_OUT:-$ROOT/target/bench}
PAGE=$ROOT/docs/book/src/benchmarks.md

# All of them: a page with only some tasks would look complete. With
# BENCH_SUMMARY_ONLY=1, rewrites the page from the last run.
bash "$ROOT/bench/run.sh"

{
  cat <<'HEAD'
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

HEAD
  # The timings' date, even when only the summary was rewritten.
  newest=
  for f in "$OUT"/results/*.json; do [[ -n $newest && ! $f -nt $newest ]] || newest=$f; done
  echo "Last run: $(date -u -r "$newest" +%Y-%m-%d)."
  echo
  cat "$OUT/results/summary.md"
} > "$PAGE"
echo "bench: wrote ${PAGE#"$ROOT"/}" >&2
