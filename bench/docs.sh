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

# All of them: a page with only some tasks would look complete.
bash "$ROOT/bench/run.sh"

{
  cat <<'HEAD'
# Benchmarks

`bytebaker` against the shell pipelines it replaces, on generated web server
logs. Each task is timed six ways: the pipeline typed at a prompt and as a
script, the recipe with `bytebaker run` on one thread and on all of them,
and the recipe compiled with `bytebaker build`, again on one thread and on
all of them. Every variant must print the same as the pipeline, or the run
fails.

The tasks are the `.bbk` files in
[`bench/recipes`](https://github.com/craftwork4498/byte-baker/tree/main/bench/recipes);
each one's header gives its shell pipeline. Run them yourself with
`mise run bench` (or `mise run bench -- grep top-ips` for some), and
regenerate this page with `mise run bench:docs`.

HEAD
  echo "Last run: $(date -u +%Y-%m-%d)."
  echo
  cat "$OUT/results/summary.md"
} > "$PAGE"
echo "bench: wrote ${PAGE#"$ROOT"/}" >&2
