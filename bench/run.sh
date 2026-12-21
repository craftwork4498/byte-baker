#!/usr/bin/env bash
# Benchmark common text-processing jobs. Each job is timed as:
#   - the shell pipeline, run inline and as an executable shell script
#   - `bytebaker run` with the recipe, on one thread and on all cores
#   - the recipe compiled with `bytebaker build`, on one thread and on all cores
#
# Usage: bench/run.sh [TASK...]    (or: mise run bench [TASK...])
#
# TASK names are recipe names in bench/recipes (e.g. `grep sed-regex`);
# with none, every recipe runs. Each recipe's header says what it compares:
#   # shell: <the equivalent shell pipeline>
#   # data: <its input, relative to the data directory>
#   # compare: sorted      (optional: compare outputs sorted)
# and its `#!/usr/bin/env -S bytebaker run ...` line gives the bytebaker flags.
#
# Environment:
#   BENCH_LINES   lines of generated log data (default 1000000)
#   BENCH_RUNS    timed runs per command (default 5)
#   BENCH_WARMUP  untimed runs first (default 1)
#   BENCH_OUT     working directory (default target/bench)
#   BENCH_SUMMARY_ONLY=1  rewrite the summary from the last run's results
#                 without running anything
#
# Results go to $BENCH_OUT/results (hyperfine JSON and summary.md).
set -euo pipefail
trap 'echo "bench: failed at line $LINENO: $BASH_COMMAND" >&2' ERR

ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${BENCH_OUT:-$ROOT/target/bench}
DATA=$OUT/data
BIN=$OUT/bin
SCRIPTS=$OUT/scripts
RES=$OUT/results
LINES=${BENCH_LINES:-1000000}
RUNS=${BENCH_RUNS:-5}
WARMUP=${BENCH_WARMUP:-1}

# mise shims pick versions by the current directory, and the commands run in
# the data directory (possibly outside the project), so put the project's real
# tool directories first on PATH.
if command -v mise >/dev/null; then
  for tool in hyperfine jq; do
    if bin=$(cd "$ROOT" && mise which "$tool" 2>/dev/null); then PATH=$(dirname "$bin"):$PATH; fi
  done
fi
for tool in hyperfine jq awk sed grep sort gzip zgrep perl; do
  command -v "$tool" >/dev/null || { echo "bench: $tool is required (try: mise install)" >&2; exit 1; }
done

mkdir -p "$OUT"
# One run at a time: a second run would regenerate the data under the first.
if command -v flock >/dev/null; then
  exec 9>"$OUT/.lock"
  flock -n 9 || { echo "bench: another benchmark run is using $OUT; wait for it to finish" >&2; exit 1; }
fi

say() { printf '\033[1m==> %s\033[0m\n' "$*" >&2; }

# ---------- recipes to run ----------
recipes=()
if (($#)); then
  for name in "$@"; do
    f=$ROOT/bench/recipes/$name.bbk
    [[ -f $f ]] || { echo "bench: no recipe bench/recipes/$name.bbk" >&2; exit 1; }
    recipes+=("$f")
  done
else
  recipes=("$ROOT"/bench/recipes/*.bbk)
fi

header() { sed -n "s/^# $2: //p" "$1" | head -1; }
bb_flags() { sed -n '1s|^#!/usr/bin/env -S bytebaker run *||p' "$1"; }

# The variants, as hyperfine names them, and those the summary shows: "shell
# script" is within noise of "shell", and "bytebaker run" of "bytebaker build".
VARIANTS=("shell" "shell script" "bytebaker run, 1 thread" "bytebaker run" "bytebaker build, 1 thread" "bytebaker build")
SHOWN=("shell" "bytebaker run, 1 thread" "bytebaker build, 1 thread" "bytebaker build")
LABELS=("shell" "run, 1 thread" "build, 1 thread" "build, all cores")
BB=$ROOT/target/release/bytebaker
tasks=()
failed=0

if [[ -n ${BENCH_SUMMARY_ONLY:-} ]]; then
  for f in "${recipes[@]}"; do
    name=$(basename "$f" .bbk)
    [[ -f $RES/$name.json ]] || { echo "bench: no results for $name; run it first" >&2; exit 1; }
    tasks+=("$name")
  done
  cd "$DATA"
else

# ---------- build ----------
say "Building bytebaker (release)"
cargo build --release --quiet -p byte-baker --manifest-path "$ROOT/Cargo.toml"

mkdir -p "$BIN" "$SCRIPTS" "$RES"
say "Compiling the recipes with bytebaker build (the first build compiles the dependencies)"
for f in "${recipes[@]}"; do
  name=$(basename "$f" .bbk)
  "$BB" build --quiet --output "$BIN/$name" "$f"
done

# ---------- data ----------
# Deterministic: the same seed and line count always give the same files.
stamp="lines=$LINES v2"
if [[ "$(cat "$DATA/.stamp" 2>/dev/null)" != "$stamp" ]]; then
  say "Generating $LINES lines of access-log data"
  rm -rf "$DATA"
  mkdir -p "$DATA/files"
  # Fields: $1 ip  $3 user  $6 method  $7 path  $9 status  $10 bytes  $11 seconds.
  # IPs follow a power law, so a few are very common (for top-ips).
  awk -v n="$LINES" -v jsonl="$DATA/access.jsonl" 'BEGIN {
    srand(42)
    split("GET POST PUT DELETE", methods, " ")
    split("200 200 200 200 200 200 200 301 404 500 503", statuses, " ")
    for (i = 1; i <= n; i++) {
      k = int(1 / (rand() * 0.999 + 0.001))
      ip = sprintf("10.%d.%d.%d", int(k / 65536) % 256, int(k / 256) % 256, k % 256)
      user = "user" (int(rand() * 99000) + 1000)
      t = int(i * 86400 / n)
      time = sprintf("[16/Dec/2026:%02d:%02d:%02d +0000]", int(t / 3600), int(t / 60) % 60, t % 60)
      method = methods[int(rand() * 4) + 1]
      path = "/api/v1/item/" int(rand() * 5000)
      status = statuses[int(rand() * 11) + 1]
      bytes = int(rand() * 50000)
      secs = sprintf("%.3f", rand() * 2)
      printf "%s - %s %s \"%s %s HTTP/1.1\" %s %d %s\n", ip, user, time, method, path, status, bytes, secs
      printf "{\"ip\":\"%s\",\"user\":\"%s\",\"method\":\"%s\",\"path\":\"%s\",\"status\":%s,\"bytes\":%d,\"seconds\":%s}\n", \
        ip, user, method, path, status, bytes, secs > jsonl
    }
  }' > "$DATA/access.log"
  for i in $(seq -w 1 200); do head -c 262144 /dev/urandom > "$DATA/files/f$i.bin"; done
  # The same log as eight rotated, gzipped files.
  mkdir -p "$DATA/logs"
  split -n l/8 -d -a 1 "$DATA/access.log" "$DATA/logs/access.log."
  for f in "$DATA"/logs/access.log.?; do gzip -6 "$f"; done
  echo "$stamp" > "$DATA/.stamp"
fi
cd "$DATA"

# ---------- run ----------
for f in "${recipes[@]}"; do
  name=$(basename "$f" .bbk)
  shell=$(header "$f" shell)
  input=$(header "$f" data)
  compare=$(header "$f" compare)
  flags=$(bb_flags "$f")
  # The pipeline as a script, the counterpart of running a .bbk file.
  printf '#!/usr/bin/env bash\n%s\n' "$shell" > "$SCRIPTS/$name.sh"
  chmod +x "$SCRIPTS/$name.sh"
  # Exit status 1 means "no match" to grep and friends, not failure.
  ok1() { printf '{ %s; } || [ $? = 1 ]' "$1"; }
  cmds=(
    "$(ok1 "$shell")"
    "$(ok1 "$SCRIPTS/$name.sh")"
    "$BB run -t 1 $flags $f $input"
    "$BB run $flags $f $input"
    "$BIN/$name -t 1 $input"
    "$BIN/$name $input"
  )

  # Every variant must print what the shell pipeline prints.
  bash -c "${cmds[0]}" > "$RES/$name.expected"
  for ((i = 1; i < ${#cmds[@]}; i++)); do
    bash -c "${cmds[$i]}" > "$RES/$name.actual"
    if [[ $compare == sorted ]]; then
      same() { cmp -s <(sort "$1") <(sort "$2"); }
    else
      same() { cmp -s "$1" "$2"; }
    fi
    if ! same "$RES/$name.expected" "$RES/$name.actual"; then
      echo "bench: $name: '${VARIANTS[$i]}' prints something different from the shell pipeline:" >&2
      diff <(head -c 100000 "$RES/$name.expected") <(head -c 100000 "$RES/$name.actual") | head -6 >&2 || true
      failed=1
    fi
  done
  rm -f "$RES/$name.actual"

  say "$name: $shell"
  args=()
  # Keep each command's stderr, to explain a failure.
  log=$RES/$name.stderr
  : > "$log"
  for i in "${!cmds[@]}"; do args+=(-n "${VARIANTS[$i]}" "{ ${cmds[$i]}; } 2>>$log"); done
  # --output=pipe: grep (and others) take shortcuts when writing to /dev/null.
  if ! hyperfine --shell=bash --output=pipe --style=none --warmup "$WARMUP" --runs "$RUNS" \
    --export-json "$RES/$name.json" "${args[@]}" >/dev/null; then
    echo "bench: $name failed; its stderr:" >&2
    tail -20 "$log" >&2
    exit 1
  fi
  tasks+=("$name")
done

fi

# ---------- summary ----------
cpu=$(sed -n 's/^model name\s*: //p' /proc/cpuinfo 2>/dev/null | head -1)
{
  echo "- Data: $LINES log lines ($(du -h access.log | cut -f1)), $RUNS runs per command"
  echo "- Machine: $(nproc) CPUs${cpu:+, $cpu}"
  echo "- bytebaker $("$BB" --version | cut -d' ' -f2)"
  echo
  variants=$(printf '%s\n' "${SHOWN[@]}" | jq -R . | jq -sc .)
  row() { printf '| %s ' "$@"; echo '|'; }
  rule() { printf '|------'; for _ in "$@"; do printf '|-----:'; done; echo '|'; }
  echo "Mean wall-clock time. The last column compares the fastest bytebaker variant with the shell."
  echo "\`bytebaker run\` on all cores is within a few per cent of \`bytebaker build\` on all cores,"
  echo "and the pipeline run as a script within a few milliseconds of the pipeline itself, so"
  echo "those columns are left out (\`target/bench/results/*.json\` has them)."
  echo
  row task "${LABELS[@]}" "vs shell"
  rule "${LABELS[@]}" ratio
  for name in "${tasks[@]}"; do
    jq -r --arg name "$name" --argjson variants "$variants" '
      def secs: if . < 0.01 then "\(. * 10000 | round / 10) ms" elif . < 0.1 then "\(. * 1000 | round) ms" else "\(. * 100 | round / 100) s" end;
      (.results | map({key: .name, value: .summary.time_wall_clock.mean}) | from_entries) as $m
      | ([$variants[] | select(startswith("bytebaker")) | $m[.]] | min) as $best
      | ($m["shell"] / $best) as $x
      | "| \($name) | " + ([$variants[] | $m[.] | secs] | join(" | ")) + " | "
        + (if ($x * 10 | round) == 10 then "about the same" elif $x >= 1 then "\($x * 10 | round / 10)× faster" else "\(1 / $x * 10 | round / 10)× slower" end) + " |"
    ' "$RES/$name.json"
  done
  echo
  echo "Peak memory (resident set):"
  echo
  row task "${LABELS[@]}"
  rule "${LABELS[@]}"
  for name in "${tasks[@]}"; do
    jq -r --arg name "$name" --argjson variants "$variants" '
      (.results | map({key: .name, value: .summary.memory_peak_resident.max}) | from_entries) as $m
      | "| \($name) | " + ([$variants[] | $m[.] / 1048576 | "\(round) MB"] | join(" | ")) + " |"
    ' "$RES/$name.json"
  done
  echo
  echo "Shell commands per task:"
  echo
  for f in "${recipes[@]}"; do
    # shellcheck disable=SC2016 # the backticks are Markdown
    printf -- '- %s: `%s`\n' "$(basename "$f" .bbk)" "$(header "$f" shell)"
  done
} | tee "$RES/summary.md"

if ((failed)); then
  echo "bench: some outputs differed from the shell pipeline (see above)" >&2
  exit 1
fi
