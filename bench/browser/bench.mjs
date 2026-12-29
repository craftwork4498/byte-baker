#!/usr/bin/env node
// Benchmark bytebaker against CyberChef, in the browser and out of it.
//
// Each task (bench/browser/tasks/*.bbk) is timed four ways:
//   - shell:          the shell pipeline in its `# shell:` header (hyperfine)
//   - bytebaker CLI:  `bytebaker run task.bbk data` (hyperfine)
//   - bytebaker web:  the web app (a release build of crates/bb-web), opened
//                     with the recipe in its URL; the data file is chosen with
//                     the app's Open file button
//   - CyberChef:      a pinned CyberChef release, with the `# cyberchef:`
//                     recipe in its URL and the data loaded the same way
//
// Web times run from choosing the file to the result being ready, the wait a
// person sees: reading the file, each app's auto-run delay (120 ms for
// bytebaker) and the run. Each app's own timer, which counts only the run, is
// kept too and shown in brackets. Page loads aren't timed, and each run gets a
// fresh browser context.
//
// Every variant must give the shell pipeline's output (trailing newlines
// aside), or the task fails: the web apps' outputs are hashed in the page.
//
// Usage: node bench/browser/bench.mjs [--docs] [TASK...]
//        (or: mise run bench:browser [TASK...]; mise run bench:browser:docs)
// First time: (cd bench/browser && npm ci && npx playwright install chromium)
//
// Environment:
//   BENCH_SCALE       data size multiplier (default 1: a 19 MB log, 16 MB binary)
//   BENCH_RUNS        timed runs per variant (default 5)
//   BENCH_WARMUP      untimed runs first (default 1)
//   BENCH_BROWSER     chromium (default) or firefox
//   BENCH_VARIANTS    which to run, comma-separated (default shell,cli,web,cyberchef)
//   BENCH_SMOKE=1     check every variant on tiny data, one run, no warm-up
//   BENCH_NO_BUILD=1  use the existing release CLI and web build
//   BENCH_HEADED=1    show the browser
//   BENCH_OUT         working directory (default target/bench/browser)
//
// Results go to $BENCH_OUT/results: results.json and summary.md. --docs also
// writes docs/book/src/benchmarks-cyberchef.md.

import { spawnSync } from 'node:child_process';
import { createHash, createCipheriv } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';
import zlib from 'node:zlib';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const env = process.env;
const SMOKE = env.BENCH_SMOKE === '1';
const SCALE = SMOKE ? 0.01 : Number(env.BENCH_SCALE ?? 1);
const RUNS = SMOKE ? 1 : Number(env.BENCH_RUNS ?? 5);
const WARMUP = SMOKE ? 0 : Number(env.BENCH_WARMUP ?? 1);
const BROWSER = env.BENCH_BROWSER ?? 'chromium';
const VARIANTS = (env.BENCH_VARIANTS ?? 'shell,cli,web,cyberchef').split(',');
const OUT = env.BENCH_OUT ?? path.join(ROOT, 'target/bench/browser');
const DATA = path.join(OUT, SMOKE ? 'data-smoke' : 'data');
const RES = path.join(OUT, SMOKE ? 'results-smoke' : 'results');
const BB = path.join(ROOT, 'target/release/bytebaker');
const DIST = path.join(ROOT, 'crates/bb-web/dist');
const RUN_TIMEOUT = 10 * 60_000;

// The CyberChef release compared against, checked by hash.
const CYBERCHEF = {
  version: 'v11.7.0',
  url: 'https://github.com/gchq/CyberChef/releases/download/v11.7.0/CyberChef_2380912b8dc8bff57db7bee5826f03ce1ea9cbba.zip',
  sha256: '8860c4eea8b35e6a1d2ab1ad34a207494787fdce4141f7b60b8b3837fb3a7acd',
};
const CC_DIR = path.join(ROOT, 'target/bench/cyberchef', CYBERCHEF.version);
const CC_PAGE = `CyberChef_${CYBERCHEF.version}.html`;

const say = (s) => process.stderr.write(`\x1b[1m==> ${s}\x1b[0m\n`);
const die = (s) => {
  process.stderr.write(`bench: ${s}\n`);
  process.exit(1);
};
const run = (cmd, args, opts = {}) => {
  const r = spawnSync(cmd, args, { stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 1 << 30, ...opts });
  if (r.error) die(`${cmd}: ${r.error.message}`);
  return r;
};
const ok = (cmd, args, opts) => {
  const r = run(cmd, args, opts);
  if (r.status !== 0) die(`${cmd} ${args.join(' ')} failed`);
  return r.stdout?.toString() ?? '';
};

// ---------- tasks ----------

const argv = process.argv.slice(2);
const DOCS = argv.includes('--docs');
const names = argv.filter((a) => a !== '--docs');
const taskDir = path.join(ROOT, 'bench/browser/tasks');
const allTasks = fs.readdirSync(taskDir).filter((f) => f.endsWith('.bbk')).map((f) => f.slice(0, -4)).sort();
if (DOCS && names.length) die('--docs runs every task; leave out the task names');
for (const n of names) if (!allTasks.includes(n)) die(`no task bench/browser/tasks/${n}.bbk`);
const tasks = (names.length ? names : allTasks).map((name) => {
  const file = path.join(taskDir, `${name}.bbk`);
  const src = fs.readFileSync(file, 'utf8');
  const header = (key) => src.match(new RegExp(`^# ${key}: (.*)$`, 'm'))?.[1];
  const t = { name, file, about: src.split('\n')[0].replace(/^# /, ''), shell: header('shell'), data: header('data'), cyberchef: header('cyberchef') };
  for (const k of ['shell', 'data', 'cyberchef']) if (!t[k]) die(`${name}.bbk has no "# ${k}:" line`);
  return t;
});

// ---------- tools and builds ----------

for (const tool of ['hyperfine', 'bash', 'unzip']) {
  if (run('sh', ['-c', `command -v ${tool}`]).status !== 0) die(`${tool} is required (try: mise install)`);
}
let playwright;
if (VARIANTS.includes('web') || VARIANTS.includes('cyberchef')) {
  try {
    playwright = await import('playwright');
  } catch {
    die('Playwright is missing: cd bench/browser && npm ci && npx playwright install ' + BROWSER);
  }
}

if (env.BENCH_NO_BUILD !== '1') {
  say('Building bytebaker (release)');
  ok('cargo', ['build', '--release', '--quiet', '-p', 'byte-baker', '--manifest-path', path.join(ROOT, 'Cargo.toml')], { stdio: 'inherit' });
  if (VARIANTS.includes('web')) {
    say('Building the web app (release)');
    ok('mise', ['run', 'web:build'], { cwd: ROOT, stdio: ['ignore', 'ignore', 'inherit'] });
  }
}
if (!fs.existsSync(BB)) die('no release build of bytebaker');
if (VARIANTS.includes('web') && !fs.existsSync(path.join(DIST, 'index.html'))) die('no web build (mise run web:build)');

if (VARIANTS.includes('cyberchef') && !fs.existsSync(path.join(CC_DIR, CC_PAGE))) {
  say(`Downloading CyberChef ${CYBERCHEF.version}`);
  const res = await fetch(CYBERCHEF.url);
  if (!res.ok) die(`downloading CyberChef: HTTP ${res.status}`);
  const zip = Buffer.from(await res.arrayBuffer());
  const got = createHash('sha256').update(zip).digest('hex');
  if (got !== CYBERCHEF.sha256) die(`CyberChef download has SHA-256 ${got}, expected ${CYBERCHEF.sha256}`);
  fs.mkdirSync(CC_DIR, { recursive: true });
  const zipPath = path.join(CC_DIR, '..', `${CYBERCHEF.version}.zip`);
  fs.writeFileSync(zipPath, zip);
  ok('unzip', ['-q', '-o', zipPath, '-d', CC_DIR]);
  fs.rmSync(zipPath);
}

// ---------- data ----------

// A small deterministic generator, so a scale always gives the same files.
function rng(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

async function makeData() {
  const lines = Math.max(1000, Math.round(200_000 * SCALE));
  const binBytes = Math.max(4096, Math.round(16 * 1024 * 1024 * SCALE / 16) * 16);
  const stamp = `lines=${lines} bin=${binBytes} v1`;
  const stampFile = path.join(DATA, '.stamp');
  if (fs.existsSync(stampFile) && fs.readFileSync(stampFile, 'utf8') === stamp) return;
  say(`Generating data (${lines} log lines, ${binBytes} random bytes)`);
  fs.rmSync(DATA, { recursive: true, force: true });
  fs.mkdirSync(DATA, { recursive: true });
  // The access log: the same shape as bench/run.sh's.
  const r = rng(42);
  const methods = ['GET', 'POST', 'PUT', 'DELETE'];
  const statuses = [200, 200, 200, 200, 200, 200, 200, 301, 404, 500, 503];
  const log = fs.openSync(path.join(DATA, 'access.log'), 'w');
  let chunk = [];
  for (let i = 1; i <= lines; i++) {
    const k = Math.floor(1 / (r() * 0.999 + 0.001));
    const ip = `10.${Math.floor(k / 65536) % 256}.${Math.floor(k / 256) % 256}.${k % 256}`;
    const t = Math.floor((i * 86400) / lines);
    const pad = (n) => String(n).padStart(2, '0');
    const time = `[16/Dec/2026:${pad(Math.floor(t / 3600))}:${pad(Math.floor(t / 60) % 60)}:${pad(t % 60)} +0000]`;
    const method = methods[Math.floor(r() * 4)];
    const p = `/api/v1/item/${Math.floor(r() * 5000)}`;
    const status = statuses[Math.floor(r() * 11)];
    chunk.push(`${ip} - user${Math.floor(r() * 99000) + 1000} ${time} "${method} ${p} HTTP/1.1" ${status} ${Math.floor(r() * 50000)} ${(r() * 2).toFixed(3)}\n`);
    if (chunk.length === 10_000) {
      fs.writeSync(log, chunk.join(''));
      chunk = [];
    }
  }
  fs.writeSync(log, chunk.join(''));
  fs.closeSync(log);
  await pipeline(fs.createReadStream(path.join(DATA, 'access.log')), zlib.createGzip({ level: 6 }), fs.createWriteStream(path.join(DATA, 'access.log.gz')));
  // Random bytes, as wrapped base64 (76 columns, like `base64`) and AES-256-CBC.
  const bin = Buffer.alloc(binBytes);
  for (let i = 0; i < binBytes; i++) bin[i] = Math.floor(r() * 256);
  fs.writeFileSync(path.join(DATA, 'random.bin'), bin);
  const b64 = bin.toString('base64').match(/.{1,76}/g).join('\n') + '\n';
  fs.writeFileSync(path.join(DATA, 'random.b64'), b64);
  const key = Buffer.from('000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f', 'hex');
  const iv = Buffer.from('0f0e0d0c0b0a09080706050403020100', 'hex');
  const c = createCipheriv('aes-256-cbc', key, iv);
  fs.writeFileSync(path.join(DATA, 'random.aes'), Buffer.concat([c.update(bin), c.final()]));
  fs.writeFileSync(stampFile, stamp);
}

// SHA-256 of a file without its trailing newlines: tools differ on whether
// they end their output with one, and the web apps never do.
function outputHash(file) {
  const fd = fs.openSync(file, 'r');
  let end = fs.fstatSync(fd).size;
  const one = Buffer.alloc(1);
  while (end > 0 && fs.readSync(fd, one, 0, 1, end - 1) === 1 && one[0] === 0x0a) end--;
  const h = createHash('sha256');
  const buf = Buffer.alloc(1 << 20);
  for (let pos = 0; pos < end; ) {
    const n = fs.readSync(fd, buf, 0, Math.min(buf.length, end - pos), pos);
    h.update(buf.subarray(0, n));
    pos += n;
  }
  fs.closeSync(fd);
  return { sha256: h.digest('hex'), bytes: end };
}

// The same, in the page (no output leaves the browser).
const PAGE_HASH = `async (bytes) => {
  let end = bytes.length;
  while (end > 0 && bytes[end - 1] === 10) end--;
  const d = await crypto.subtle.digest('SHA-256', bytes.subarray(0, end));
  return { sha256: [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, '0')).join(''), bytes: end };
}`;

// ---------- a static server for both apps and the data ----------

const MIME = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.json': 'application/json', '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon', '.ttf': 'font/ttf', '.woff': 'font/woff', '.woff2': 'font/woff2', '.txt': 'text/plain' };
function serve() {
  const roots = { bb: DIST, cc: CC_DIR, data: DATA };
  const server = http.createServer((req, res) => {
    const [, top, ...rest] = decodeURIComponent(new URL(req.url, 'http://x').pathname).split('/');
    const root = roots[top];
    let file = root && path.join(root, rest.join('/') || 'index.html');
    if (!root || !file.startsWith(root + path.sep) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { 'content-type': MIME[path.extname(file)] ?? 'application/octet-stream', 'content-length': fs.statSync(file).size, 'cache-control': 'no-store' });
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve(server)));
}

// ---------- shell and CLI ----------

function hyperfine(t, json) {
  const okExit = (c) => `{ ${c}; } || [ $? = 1 ]`; // grep's "no match"
  const cmds = [];
  if (VARIANTS.includes('shell')) cmds.push(['shell', okExit(t.shell)]);
  if (VARIANTS.includes('cli')) cmds.push(['cli', `${BB} run ${t.file} ${t.data}`]);
  if (!cmds.length) return {};
  const args = ['--shell=bash', '--output=pipe', '--style=none', '--warmup', String(WARMUP), '--runs', String(RUNS), '--export-json', json];
  for (const [n, c] of cmds) args.push('-n', n, c);
  const r = run('hyperfine', args, { cwd: DATA, stdio: ['ignore', 'ignore', 'inherit'] });
  if (r.status !== 0) die(`${t.name}: hyperfine failed`);
  const out = {};
  for (const res of JSON.parse(fs.readFileSync(json, 'utf8')).results) {
    const w = res.summary.time_wall_clock;
    out[res.name] = { mean: w.mean * 1000, stddev: (w.stddev ?? 0) * 1000, min: w.min * 1000, runs: w.count };
  }
  return out;
}

// ---------- the browser ----------

// Put `name` (served from /data/) into a page's file input, timed from the
// moment the file is chosen. Returns performance.now() at that moment.
const CHOOSE_FILE = `async ([selector, url, name]) => {
  const blob = await (await fetch(url)).blob();
  const dt = new DataTransfer();
  dt.items.add(new File([blob], name));
  const input = document.querySelector(selector);
  window.__benchT0 = performance.now();
  window.__benchT0Date = Date.now();
  input.files = dt.files;
  input.dispatchEvent(new Event('change', { bubbles: true }));
  return window.__benchT0;
}`;

const stats = (xs) => {
  const mean = xs.reduce((a, b) => a + b, 0) / xs.length;
  const sd = Math.sqrt(xs.reduce((a, b) => a + (b - mean) ** 2, 0) / Math.max(1, xs.length - 1));
  return { mean, stddev: sd, min: Math.min(...xs), runs: xs.length };
};

// bytebaker's web app marks <body> with data-bb-run-start/-end/-ms/runs
// (crates/bb-web, util::mark_body) and exposes window.bytebakerOutput().
async function bbWebRun(browser, t, url, check) {
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  try {
    await page.goto(url);
    // The first run, on the empty input, shows the app is ready.
    await page.waitForFunction(() => document.body.dataset.bbRuns && !document.body.textContent.includes('running…'), null, { timeout: 60_000 });
    const runsBefore = Number(await page.evaluate(() => document.body.dataset.bbRuns));
    const t0 = await page.evaluate(`(${CHOOSE_FILE})(${JSON.stringify(['input[type=file]:not([accept])', `/data/${t.data}`, t.data])})`);
    const done = () =>
      page.waitForFunction(
        ([t0, before]) => {
          const d = document.body.dataset;
          return Number(d.bbRuns) > before && Number(d.bbRunStart) >= t0 && Number(d.bbRunEnd) >= Number(d.bbRunStart);
        },
        [t0, runsBefore],
        { timeout: RUN_TIMEOUT, polling: 'raf' },
      );
    await done();
    // A run that starts within 500 ms more replaces this one (it shouldn't).
    let marks = await page.evaluate(() => ({ ...document.body.dataset }));
    await page.waitForTimeout(500);
    const later = await page.evaluate(() => ({ ...document.body.dataset }));
    if (later.bbRuns !== marks.bbRuns) {
      process.stderr.write(`bench: ${t.name}: bytebaker web ran again after the file loaded; timing the last run\n`);
      await done();
      marks = await page.evaluate(() => ({ ...document.body.dataset }));
    }
    const result = { total: Number(marks.bbRunEnd) - t0, own: Number(marks.bbRunMs) };
    if (check) {
      result.output = await page.evaluate(`(${PAGE_HASH})(window.bytebakerOutput())`);
      if (result.output.bytes === 0) result.shown = await page.locator('.meta').allTextContents();
    }
    return result;
  } finally {
    await ctx.close();
  }
}

// CyberChef: window.app; the worker waiter's bakingComplete() runs when the
// output is ready, and bakeStartTime is when the bake began.
async function cyberchefRun(browser, t, url, check) {
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  try {
    await page.goto(url);
    await page.waitForFunction(() => window.app && app.appLoaded && app.workerLoaded && !app.baking && app.getRecipeConfig().length > 0, null, { timeout: 60_000 });
    // Let the bake on the empty input finish, then watch for bakes.
    await page.waitForTimeout(300);
    await page.waitForFunction(() => !app.baking, null, { timeout: 60_000 });
    await page.evaluate(() => {
      window.__bakes = [];
      const w = app.manager.worker;
      const orig = w.bakingComplete.bind(w);
      w.bakingComplete = (...a) => {
        window.__bakes.push({ end: performance.now(), start: w.bakeStartTime, own: Date.now() - w.bakeStartTime });
        return orig(...a);
      };
    });
    await page.evaluate(`(${CHOOSE_FILE})(${JSON.stringify(['#open-file', `/data/${t.data}`, t.data])})`);
    // The first bake that began after the file was chosen; then wait until
    // no other starts for 500 ms, and time the last.
    const after = () => page.evaluate(() => window.__bakes.filter((b) => b.start >= window.__benchT0Date - 1));
    await page.waitForFunction(() => window.__bakes.some((b) => b.start >= window.__benchT0Date - 1), null, { timeout: RUN_TIMEOUT, polling: 'raf' });
    let seen = (await after()).length;
    for (;;) {
      await page.waitForTimeout(500);
      await page.waitForFunction(() => !app.baking, null, { timeout: RUN_TIMEOUT });
      const n = (await after()).length;
      if (n === seen) break;
      seen = n;
    }
    const bakes = await after();
    const last = bakes[bakes.length - 1];
    const t0 = await page.evaluate(() => window.__benchT0);
    const result = { total: last.end - t0, own: last.own, bakes: bakes.length };
    if (check) {
      result.output = await page.evaluate(`(async () => {
        const ow = app.manager.output;
        const dish = ow.getOutputDish(app.manager.tabs.getActiveTab('output'));
        const buf = await ow.getDishBuffer(dish);
        return (${PAGE_HASH})(new Uint8Array(buf));
      })()`);
    }
    return result;
  } finally {
    await ctx.close();
  }
}

async function timeWeb(label, fn, browser, t, url, expected) {
  const first = await fn(browser, t, url, true);
  if (first.output.sha256 !== expected.sha256) {
    return { error: `output differs from the shell's (${first.output.bytes} bytes, expected ${expected.bytes})${first.shown ? `; app says: ${first.shown.join(' ')}` : ''}` };
  }
  // The checked run counts as the first warm-up, or as the only run in a smoke test.
  const runs = SMOKE ? [first] : [];
  for (let i = 1; i < WARMUP; i++) await fn(browser, t, url, false);
  while (runs.length < RUNS) {
    runs.push(await fn(browser, t, url, false));
    process.stderr.write(`    ${label} run ${runs.length}/${RUNS}: ${Math.round(runs.at(-1).total)} ms\n`);
  }
  return { ...stats(runs.map((r) => r.total)), own: stats(runs.map((r) => r.own)) };
}

// ---------- main ----------

await makeData();
fs.mkdirSync(RES, { recursive: true });
const server = await serve();
const base = `http://127.0.0.1:${server.address().port}`;
let browser, browserVersion;
if (playwright) {
  browser = await playwright[BROWSER].launch({ headless: env.BENCH_HEADED !== '1' });
  browserVersion = `${BROWSER} ${browser.version()}`;
}

const results = [];
let failed = false;
try {
  for (const t of tasks) {
    say(`${t.name}: ${t.shell}`);
    const r = { task: t.name, about: t.about, shell: t.shell, cyberchef: t.cyberchef, input: t.data, inputBytes: fs.statSync(path.join(DATA, t.data)).size, times: {}, errors: {} };
    // The reference output, and the CLI's.
    const expectedFile = path.join(RES, `${t.name}.expected`);
    ok('bash', ['-c', `{ ${t.shell}; } > ${expectedFile} || [ $? = 1 ]`], { cwd: DATA });
    const expected = outputHash(expectedFile);
    r.outputBytes = expected.bytes;
    if (VARIANTS.includes('cli')) {
      const actual = path.join(RES, `${t.name}.cli`);
      ok('bash', ['-c', `${BB} run ${t.file} ${t.data} > ${actual}`], { cwd: DATA });
      if (outputHash(actual).sha256 !== expected.sha256) r.errors.cli = 'output differs from the shell pipeline\'s';
      fs.rmSync(actual);
    }
    fs.rmSync(expectedFile);
    Object.assign(r.times, hyperfine(t, path.join(RES, `${t.name}.hyperfine.json`)));
    if (VARIANTS.includes('web')) {
      const share = ok(BB, ['share', '--no-input', '--url', `${base}/bb/`, t.file]).trim();
      const w = await timeWeb('bytebaker web', bbWebRun, browser, t, share, expected);
      if (w.error) r.errors.web = w.error;
      else r.times.web = w;
    }
    if (VARIANTS.includes('cyberchef')) {
      const url = `${base}/cc/${CC_PAGE}#recipe=${encodeURIComponent(t.cyberchef)}`;
      const c = await timeWeb('CyberChef', cyberchefRun, browser, t, url, expected);
      if (c.error) r.errors.cyberchef = c.error;
      else r.times.cyberchef = c;
    }
    for (const [v, e] of Object.entries(r.errors)) {
      process.stderr.write(`bench: ${t.name}: ${v}: ${e}\n`);
      failed = true;
    }
    results.push(r);
  }
} finally {
  await browser?.close();
  server.close();
}

// ---------- summary ----------

const fmt = (ms) => (ms === undefined ? '–' : ms < 10 ? `${ms.toFixed(1)} ms` : ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(2)} s`);
const size = (b) => (b < 1 << 20 ? `${Math.round(b / 1024)} KB` : `${(b / (1 << 20)).toFixed(1)} MB`);
const cell = (r, v) => {
  if (r.errors[v]) return 'failed';
  const x = r.times[v];
  if (!x) return '–';
  return x.own ? `${fmt(x.mean)} (${fmt(x.own.mean)})` : fmt(x.mean);
};
const ratio = (r) => {
  const w = r.times.web?.mean, c = r.times.cyberchef?.mean;
  if (!w || !c) return '–';
  const x = c / w;
  return Math.abs(x - 1) < 0.05 ? 'about the same' : x > 1 ? `${x.toFixed(1)}× faster` : `${(1 / x).toFixed(1)}× slower`;
};
const bbVersion = ok(BB, ['--version']).trim().split(' ')[1];
const cpu = (os.cpus()[0]?.model ?? '').trim();
const summary = [
  `- Data: ${results.map((r) => r.input).filter((v, i, a) => a.indexOf(v) === i).map((f) => `${f} ${size(fs.statSync(path.join(DATA, f)).size)}`).join(', ')}; ${RUNS} runs per variant${SMOKE ? ' (smoke test: tiny data, not real timings)' : ''}`,
  `- Machine: ${os.cpus().length} CPUs${cpu ? `, ${cpu}` : ''}, ${os.platform()}`,
  `- bytebaker ${bbVersion}; CyberChef ${CYBERCHEF.version}${browserVersion ? `; ${browserVersion} (Playwright, headless)` : ''}`,
  '',
  'Mean wall-clock time. Web times run from choosing the file to the result being ready;',
  "in brackets is each app's own timer, which counts only the run. The last column compares",
  'the two web apps.',
  '',
  '| task | input | output | shell | bytebaker CLI | bytebaker web | CyberChef | web vs CyberChef |',
  '|------|-----:|-----:|-----:|-----:|-----:|-----:|-----:|',
  ...results.map((r) => `| ${r.task} | ${size(r.inputBytes)} | ${size(r.outputBytes)} | ${cell(r, 'shell')} | ${cell(r, 'cli')} | ${cell(r, 'web')} | ${cell(r, 'cyberchef')} | ${ratio(r)} |`),
  '',
  'Tasks:',
  '',
  ...results.map((r) => `- ${r.task}: ${r.about} Shell: \`${r.shell}\`; CyberChef: \`${r.cyberchef}\``),
  '',
].join('\n');
fs.writeFileSync(path.join(RES, 'results.json'), JSON.stringify({ date: new Date().toISOString(), smoke: SMOKE, scale: SCALE, runs: RUNS, browser: browserVersion, bytebaker: bbVersion, cyberchef: CYBERCHEF.version, results }, null, 2));
fs.writeFileSync(path.join(RES, 'summary.md'), summary);
process.stdout.write(summary);

if (DOCS) {
  if (SMOKE || failed) die('not writing the docs page from a smoke test or a failed run');
  const page = path.join(ROOT, 'docs/book/src/benchmarks-cyberchef.md');
  const head = `# Benchmarks against CyberChef

The same jobs done four ways: as a shell pipeline, with \`bytebaker run\`, in
Byte Baker's web app and in [CyberChef](https://gchq.github.io/CyberChef/).
Both web apps run in the same headless browser, driven by Playwright, with
the data file chosen with each app's Open file button. Every variant must give
the shell pipeline's output (trailing newlines aside), or the run fails.

The tasks are the \`.bbk\` files in
[\`bench/browser/tasks\`](https://github.com/craftwork4498/byte-baker/tree/main/bench/browser/tasks);
each one's header gives its shell pipeline and CyberChef recipe. Run them
with \`mise run bench:browser\`, and regenerate this page with
\`mise run bench:browser:docs\` (see \`bench/browser/bench.mjs\` for the
details and settings). For \`bytebaker run\` on bigger inputs and on all
cores, see [Benchmarks](benchmarks.md).

Last run: ${new Date().toISOString().slice(0, 10)}.

`;
  fs.writeFileSync(page, head + summary);
  say(`wrote ${path.relative(ROOT, page)}`);
  // The first time, list the page after Benchmarks in the book's contents.
  const contents = path.join(ROOT, 'docs/book/src/SUMMARY.md');
  const toc = fs.readFileSync(contents, 'utf8');
  if (!toc.includes('(benchmarks-cyberchef.md)')) {
    const updated = toc.replace(/^(\s*)- \[Benchmarks\]\(benchmarks\.md\)\n/m, (line, indent) => `${line}${indent}- [Benchmarks against CyberChef](benchmarks-cyberchef.md)\n`);
    if (updated === toc) say('add benchmarks-cyberchef.md to docs/book/src/SUMMARY.md by hand');
    else fs.writeFileSync(contents, updated);
  }
}
if (failed) die('some variants failed (see above)');
