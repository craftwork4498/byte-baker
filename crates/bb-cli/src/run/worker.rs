//! Running records: the per-thread [`Worker`] and the parallel runner.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};

use anyhow::{Result, bail};
use bb_core::{Ctx, Env, Options, Plan, Recipe, RecordMeta, State, Value};

use super::input::{Item, SyncSource, display_name};
use super::output::{Out, Render, Rendered};

/// `-v name=value` variables, shared by all records.
type Globals = Option<Rc<BTreeMap<String, Value>>>;

/// Runs the recipe on records. Not `Send`: each thread builds its own.
pub(super) struct Worker {
    pub(super) plan: Plan,
    pub(super) ctx: Ctx,
    pub(super) globals: Globals,
    /// Recipes that never touch variables share one empty environment.
    pub(super) shared_env: Option<Env>,
    /// Kept across records by the stateful ops (and shared with the `collect` tail).
    pub(super) state: State,
    /// Display names of the inputs, by index (`$file`).
    pub(super) files: Vec<Rc<str>>,
    pub(super) render: Render,
    /// The last record's environment, reused when the record didn't keep it.
    env_cache: std::cell::RefCell<Option<Env>>,
}

impl Worker {
    pub(super) fn new(
        plan: Plan,
        ctx: Ctx,
        vars: &[(String, String)],
        files: &[String],
        render: Render,
        state: State,
    ) -> Worker {
        let globals: Globals = (!vars.is_empty())
            .then(|| Rc::new(vars.iter().map(|(k, v)| (k.clone(), Value::Text(v.clone()))).collect()));
        let shared_env = (!plan.uses_vars()).then(|| Env::with_state(&state));
        let files = files.iter().map(|f| Rc::from(f.as_str())).collect();
        Worker { plan, ctx, globals, shared_env, state, files, render, env_cache: Default::default() }
    }

    fn record_env(&self, item: &Item) -> Env {
        let meta = RecordMeta { file: self.files[item.file_idx].clone(), line: item.line, index: item.index };
        let mut cache = self.env_cache.borrow_mut();
        if let Some(env) = cache.as_mut()
            && env.reuse_for(meta.clone())
        {
            return env.clone();
        }
        let env = Env::for_record(meta, self.globals.clone(), &self.state);
        *cache = Some(env.clone());
        env
    }

    pub(super) async fn run(&self, item: Item) -> Rendered {
        let env = match &self.shared_env {
            Some(e) => e.clone(),
            None => self.record_env(&item),
        };
        self.run_in(item, env).await
    }

    async fn run_in(&self, mut item: Item, env: Env) -> Rendered {
        let value = std::mem::replace(&mut item.value, Value::Null);
        let input = (self.render.jsonl && item.line.is_some()).then(|| value.to_json());
        let outcome = self.plan.run(value, &self.ctx, &env).await;
        let mut r = self.render.record(&item, &self.files[item.file_idx], input, outcome);
        r.stop = env.stopped();
        r
    }

    /// Run once on everything gathered from `inputs` (--slurp, or after
    /// `collect`): a record with no file of its own; `$files` lists them.
    pub(super) async fn run_gathered(&self, value: Value, inputs: &[PathBuf]) -> Rendered {
        let files: Vec<Value> = inputs.iter().map(|p| Value::Text(display_name(p))).collect();
        let item = Item { file_idx: 0, line: None, index: 1, value };
        let env = self.record_env(&item);
        env.set("files", Value::List(files));
        self.run_in(item, env).await
    }

    /// Run a record through a plan without async ops.
    pub(super) fn run_sync(&self, mut item: Item) -> Rendered {
        let env = match &self.shared_env {
            Some(e) => e.clone(),
            None => self.record_env(&item),
        };
        let value = std::mem::replace(&mut item.value, Value::Null);
        let input = (self.render.jsonl && item.line.is_some()).then(|| value.to_json());
        let outcome = self.plan.run_sync(value, &self.ctx, &env);
        let mut r = self.render.record(&item, &self.files[item.file_idx], input, outcome);
        r.stop = env.stopped();
        r
    }
}

/// Records, or the error that ended the input.
type Batch = Vec<Result<Item>>;

/// Most records, and bytes, per batch handed to a worker thread.
const BATCH_RECORDS: usize = 1024;
const BATCH_BYTES: usize = 1 << 16;

/// What each worker thread needs to build its own [`Worker`].
#[derive(Clone)]
pub(super) struct WorkerSetup {
    pub(super) recipe: Recipe,
    pub(super) opts: Options,
    pub(super) vars: Vec<(String, String)>,
    pub(super) files: Vec<String>,
    pub(super) render: Render,
}

/// Run a sync recipe on `threads` worker threads. One thread reads records
/// into numbered batches, the workers run and render them, and this thread
/// writes them back in order. Returns `Some(code)` to stop early.
pub(super) fn run_parallel(
    threads: usize,
    setup: WorkerSetup,
    mut source: SyncSource,
    out: &mut Out,
) -> Result<Option<ExitCode>> {
    let (work_tx, work_rx) = mpsc::sync_channel::<(u64, Batch)>(threads * 2);
    let work_rx = Arc::new(Mutex::new(work_rx));
    let (done_tx, done_rx) = mpsc::channel::<(u64, Vec<Rendered>)>();
    // Bounds the batches between reader and writer (read but not yet
    // written), so a slow record can't make the others pile up in memory.
    let (permit_tx, permit_rx) = mpsc::sync_channel::<()>(threads * 4);

    // The threads aren't joined: on an early exit the reader may be blocked
    // on stdin, and leaving `main` ends the process anyway. Otherwise they
    // finish once their channels close.
    std::thread::Builder::new().name("bb-reader".into()).spawn(move || {
        let mut seq = 0u64;
        let mut send = |batch: Batch| {
            let sent = permit_tx.send(()).is_ok() && work_tx.send((seq, batch)).is_ok();
            seq += 1;
            sent
        };
        let (mut batch, mut bytes) = (Vec::new(), 0);
        while let Some(r) = source.next() {
            let stop = r.is_err();
            if let Ok(item) = &r {
                bytes += match &item.value {
                    Value::Text(t) => t.len(),
                    Value::Bytes(b) => b.len(),
                    _ => 16,
                };
            }
            batch.push(r);
            if stop || batch.len() >= BATCH_RECORDS || bytes >= BATCH_BYTES || !source.has_buffered() {
                if !send(std::mem::take(&mut batch)) || stop {
                    return;
                }
                bytes = 0;
            }
        }
        if !batch.is_empty() {
            send(batch);
        }
    })?;

    for i in 0..threads {
        let WorkerSetup { recipe, opts, vars, files, render } = setup.clone();
        let (work_rx, done_tx) = (work_rx.clone(), done_tx.clone());
        std::thread::Builder::new().name(format!("bb-worker-{i}")).spawn(move || {
            let plan = Plan::new(&recipe).expect("the recipe compiled on the main thread");
            let worker = Worker::new(plan, Ctx::with_options(opts), &vars, &files, render, State::default());
            loop {
                let next = work_rx.lock().map_err(drop).and_then(|rx| rx.recv().map_err(drop));
                let Ok((seq, batch)) = next else { return };
                let mut done: Vec<Rendered> = Vec::new();
                for r in batch {
                    let r = match r {
                        Ok(item) => worker.run_sync(item),
                        Err(e) => Rendered {
                            file_idx: 0,
                            out: None,
                            values: Vec::new(),
                            error: None,
                            fatal: Some(e),
                            stop: false,
                        },
                    };
                    // Join plain outputs for the same file into one buffer,
                    // so the writer handles a few writes per batch, not one per record.
                    if let (Some(last), None, None, false) = (done.last_mut(), &r.error, &r.fatal, r.stop)
                        && last.error.is_none()
                        && last.fatal.is_none()
                        && !last.stop
                        && !render.per_record
                        && last.file_idx == r.file_idx
                    {
                        if let Some(bytes) = r.out {
                            last.out.get_or_insert_with(Vec::new).extend_from_slice(&bytes);
                        }
                        last.values.extend(r.values);
                        continue;
                    }
                    done.push(r);
                }
                if done_tx.send((seq, done)).is_err() {
                    return;
                }
            }
        })?;
    }
    drop(done_tx);

    let mut pending: BTreeMap<u64, Vec<Rendered>> = BTreeMap::new();
    let mut next = 0u64;
    for (seq, done) in done_rx {
        pending.insert(seq, done);
        while let Some(done) = pending.remove(&next) {
            for r in done {
                if let Some(code) = out.handle(r)? {
                    return Ok(Some(code));
                }
                if out.stopped {
                    // The other threads are left to finish (or block on input);
                    // the process ends once the run is wrapped up.
                    return Ok(None);
                }
            }
            let _ = permit_rx.recv();
            next += 1;
        }
    }
    if !pending.is_empty() {
        bail!("a worker thread stopped unexpectedly");
    }
    Ok(None)
}
