//! The sandboxed Rhai engine (spec 135, ADR 0042).
//!
//! Built from `Engine::new_raw` so the standard package never loads: no
//! files, no time, no random, no `eval`. `import` and `curry` are disabled.
//! Closures do not capture (`no_closure`). `print` and `debug` write the run's
//! own log, never the server's output. `debug` stops at 64 KiB of its text in
//! that log. Measured on rhai 1.27.0.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rhai::{Dynamic, Scope};

use xlarge_platform::error::{AppError, Result};

mod collections;
mod growth;
mod halt;
mod json;
mod sandbox;
mod values;

use collections::*;
use growth::*;
use halt::*;
use json::*;
use sandbox::*;
use values::*;

/// 100,000 operations a run (spec 135).
pub const MOST_OPERATIONS: u64 = 100_000;
/// Two seconds of wall time.
pub const WALL_SECS: u64 = 2;
/// 16 MiB for one string.
pub const STRING_MAX: usize = 16 * 1024 * 1024;
/// Array elements; with the string cap this is the memory ceiling.
pub const ARRAY_MAX: usize = 1_048_576;
/// Map entries.
pub const MAP_MAX: usize = 65_536;
/// Rhai call depth (spec 135). Also how deep a value may nest, and how far a
/// walk follows a cycle, before the run is refused.
pub const CALL_DEPTH: usize = 32;
/// The stack of the thread a run is evaluated on.
///
/// Rhai 1.27.0 can limit how many elements an array or a map holds, and how
/// deep an expression parses (`set_max_expr_depths`). It cannot limit how deep
/// a value built at run time may nest (`set_max_array_size` is a count).
/// Measured on rhai 1.27.0, an indexer for an array or a map cannot be
/// registered, and a literal is built in the evaluator. The writes this engine
/// can replace refuse past [`CALL_DEPTH`]. `==` and `!=` stop at the same cap,
/// so a literal or an index write cannot overflow this stack.
///
/// Only the interpreter runs on this thread. An action a script calls runs on
/// the server's own (`product::Door`), so what an action needs is not counted
/// here. What the interpreter needs is bounded by [`CALL_DEPTH`] and by how
/// deep Rhai lets an expression nest: 64 levels in a script and 32 in a
/// function in a release build, half of that in a debug build.
/// Measured on 2026-12-12, rhai 1.27.0 and rustc 1.100.1, as the deepest mark
/// left on a painted stack by scripts nested to those caps, some written by
/// hand and some found by a search. The deepest found:
///
/// | Build | Needed |
/// |---|---|
/// | Linux aarch64, release | 2,316 KiB |
/// | Linux aarch64, debug | 4,836 KiB |
/// | macOS aarch64, debug | 4,648 KiB |
///
/// 16 MiB is three times the largest, and seven times what a server's build
/// needs. It is address space: a page no run reaches is never given memory,
/// and eight runs at once is the most there are. It was 2 MiB, which such a
/// script went past in a release build, and the process ended with it.
pub const SCRIPT_STACK: usize = 16 * 1024 * 1024;
/// Registry calls a run.
pub const MOST_CALLS: u32 = 50;
/// Lines kept in one run's log. Past this, or past [`LOG_MAX_BYTES`], the
/// rest is dropped and one notice is kept. Low enough that a script can still
/// reach it inside the operation cap once operators take the slow path.
pub const LOG_MAX_LINES: usize = 8_000;
/// One mebibyte of log text for one run.
pub const LOG_MAX_BYTES: usize = 1024 * 1024;
/// Debug text kept in one run's log. Past this, later `debug` lines are
/// dropped and one notice is kept. `print` is not this cap: a print after it
/// still lands.
pub const DEBUG_MAX_BYTES: usize = 64 * 1024;
const LOG_TRUNCATED: &str = "log truncated";
const DEBUG_TRUNCATED: &str = "debug truncated";

/// What a run's wall time is read from: `Instant::now` on a server.
pub type Now = fn() -> Instant;

/// A clock that does not move, for a test that is not about the wall: a busy
/// machine then never ends its run as `scripts.too_long`. The operation and
/// call limits still end it.
pub fn stopped_clock() -> Instant {
    static AT: OnceLock<Instant> = OnceLock::new();
    *AT.get_or_init(Instant::now)
}

/// The ceilings for one run. The owner may lower any, never raise past these.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub operations: u64,
    pub wall: Duration,
    pub string: usize,
    pub array: usize,
    pub map: usize,
    pub depth: usize,
    pub calls: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            operations: MOST_OPERATIONS,
            wall: Duration::from_secs(WALL_SECS),
            string: STRING_MAX,
            array: ARRAY_MAX,
            map: MAP_MAX,
            depth: CALL_DEPTH,
            calls: MOST_CALLS,
        }
    }
}

impl Limits {
    /// Lower any ceiling the owner asked for, never raise past the build's.
    pub fn capped(self, asked: Limits) -> Self {
        Self {
            operations: asked.operations.min(self.operations).max(1),
            wall: asked.wall.min(self.wall).max(Duration::from_millis(1)),
            string: asked.string.min(self.string).max(1),
            array: asked.array.min(self.array).max(1),
            map: asked.map.min(self.map).max(1),
            depth: asked.depth.min(self.depth).max(1),
            calls: asked.calls.min(self.calls).max(1),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Ok,
    Operations,
    Time,
    Memory,
    Depth,
    Calls,
    Refused,
    Error,
}

/// What a finished run leaves: the answer, the log, how it ended, how long.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub answer: serde_json::Value,
    pub log: Vec<String>,
    pub ended: Ended,
    pub elapsed: Duration,
    /// How many approvals its calls asked for. What they would have written is
    /// not stored until somebody decides.
    pub waits: usize,
}

/// Who `call` reaches: the registry, as the script, with its grants.
pub trait Call: Send + Sync {
    /// Whether this action may be called, before its input is walked or
    /// converted. A refusal here costs no conversion.
    fn allowed(&self, action: &str) -> std::result::Result<(), String>;

    fn call(
        &self,
        action: &str,
        input: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, String>;
}

struct RunLog {
    lines: Vec<String>,
    bytes: usize,
    truncated: bool,
    debug_bytes: usize,
    debug_capped: bool,
}

impl RunLog {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            bytes: 0,
            truncated: false,
            debug_bytes: 0,
            debug_capped: false,
        }
    }

    fn push(&mut self, line: &str) {
        if self.truncated {
            return;
        }
        let bytes = line.len();
        if self.lines.len() >= LOG_MAX_LINES || self.bytes.saturating_add(bytes) > LOG_MAX_BYTES {
            self.lines.push(LOG_TRUNCATED.to_string());
            self.truncated = true;
            return;
        }
        self.bytes += bytes;
        self.lines.push(line.to_string());
    }

    /// `debug` shares the log, and it also stops at [`DEBUG_MAX_BYTES`].
    /// A line that would pass that cap is dropped. One notice is kept, and a
    /// later `print` still lands.
    fn push_debug(&mut self, line: &str) {
        if self.truncated || self.debug_capped {
            return;
        }
        let bytes = line.len();
        if self.debug_bytes.saturating_add(bytes) > DEBUG_MAX_BYTES {
            self.debug_capped = true;
            self.push(DEBUG_TRUNCATED);
            return;
        }
        let before = self.lines.len();
        self.push(line);
        if self.lines.len() > before && self.lines.last().map(String::as_str) != Some(LOG_TRUNCATED)
        {
            self.debug_bytes += bytes;
        }
    }
}

thread_local! {
    static CALL: RefCell<Option<Arc<dyn Call>>> = const { RefCell::new(None) };
    static LOG: RefCell<RunLog> = RefCell::new(RunLog::new());
    static CALLS: Cell<u32> = const { Cell::new(0) };
    static MOST: Cell<u32> = const { Cell::new(MOST_CALLS) };
    static RUN_LIMITS: Cell<Limits> = const {
        Cell::new(Limits {
            operations: MOST_OPERATIONS,
            wall: Duration::from_secs(WALL_SECS),
            string: STRING_MAX,
            array: ARRAY_MAX,
            map: MAP_MAX,
            depth: CALL_DEPTH,
            calls: MOST_CALLS,
        })
    };
    /// Set when text of an array or a map would pass the string cap. Interpolation
    /// swallows a `to_string` error and formats the value anyway, so that path
    /// returns a short string and this flag makes the run stop as memory.
    static OVER_STRING: Cell<bool> = const { Cell::new(false) };
    /// Operations seen by `on_progress`, including those inside a closure a
    /// native is calling. Rhai's own counter is a copy for that call.
    static OPS: Cell<u64> = const { Cell::new(0) };
}

fn run_limits() -> Limits {
    RUN_LIMITS.with(|limits| limits.get())
}

/// SHA-256 of the script text, hex, so what was read is what runs.
pub fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// SHA-256 of the text and the grants, as one JSON object. The same text
/// with different grants is a different version from the one a screen already
/// showed. The encoding carries each part's length, so a null in the text
/// cannot be read as the start of the grants.
pub fn version_digest(text: &str, grants: &[String]) -> String {
    let raw = serde_json::json!({ "text": text, "grants": grants });
    digest(&raw.to_string())
}

/// Run `source` with `input` bound as `input`, through `call`.
///
/// The evaluation runs on a thread of [`SCRIPT_STACK`] bytes. A panic on that
/// thread is a stopped run; a value past the depth cap never reaches the
/// stack, so the process is not aborted.
pub fn run(
    limits: Limits,
    now: Now,
    source: &str,
    input: serde_json::Value,
    call: Arc<dyn Call>,
) -> Result<Outcome> {
    run_on(SCRIPT_STACK, limits, now, source, input, call)
}

/// [`run`] on a thread of `stack` bytes, so a test can hold the margin.
fn run_on(
    stack: usize,
    limits: Limits,
    now: Now,
    source: &str,
    input: serde_json::Value,
    call: Arc<dyn Call>,
) -> Result<Outcome> {
    let limits = Limits::default().capped(limits);
    let source = source.to_owned();
    let spawned = std::thread::Builder::new()
        .name("script".into())
        .stack_size(stack)
        .spawn(move || run_here(limits, now, &source, input, call));
    match spawned {
        Ok(handle) => match handle.join() {
            Ok(outcome) => outcome,
            Err(_) => Err(AppError::internal("scripts.stopped")),
        },
        Err(_) => Err(AppError::internal("scripts.stopped")),
    }
}

fn run_here(
    limits: Limits,
    now: Now,
    source: &str,
    input: serde_json::Value,
    call: Arc<dyn Call>,
) -> Result<Outcome> {
    let start = now();
    CALL.with(|slot| *slot.borrow_mut() = Some(call));
    LOG.with(|log| *log.borrow_mut() = RunLog::new());
    CALLS.with(|n| n.set(0));
    MOST.with(|n| n.set(limits.calls));
    RUN_LIMITS.with(|slot| slot.set(limits));
    OVER_STRING.with(|n| n.set(false));
    OPS.with(|n| n.set(0));

    let engine = sandboxed(limits, now, start);
    let mut scope = Scope::new();
    scope.push("input", json_to_dynamic(&input));

    let result = engine.eval_with_scope::<Dynamic>(&mut scope, source);
    CALL.with(|slot| *slot.borrow_mut() = None);
    // A value a script built and left in a variable is refused here: the read
    // guard above only sees the values a script reads again.
    let left_deep = scope
        .iter_raw()
        .find_map(|(_, _, value)| exceeds(value, 0, limits.depth))
        .is_some();
    let log = LOG.with(|log| log.borrow().lines.clone());
    let elapsed = now().saturating_duration_since(start);
    let over_string = OVER_STRING.with(|n| n.replace(false));

    if over_string {
        return memory_outcome(log, elapsed);
    }

    match result {
        Ok(value) => {
            if let Some(stop) = exceeds(&value, 0, limits.depth) {
                return depth_outcome(log, elapsed, stop);
            }
            if left_deep {
                return depth_outcome(log, elapsed, Walk::Depth);
            }
            let (arrays, maps, bytes) = measure(&value);
            if arrays > limits.array || maps > limits.map || bytes > limits.string {
                return memory_outcome(log, elapsed);
            }
            let answer = match dynamic_to_json(&value) {
                Ok(answer) => cap_answer(answer),
                Err(stop) => return depth_outcome(log, elapsed, stop),
            };
            Ok(Outcome {
                answer,
                log,
                ended: Ended::Ok,
                elapsed,
                waits: 0,
            })
        }
        Err(err) => {
            let (ended, code) = classify(&err);
            let mut error = AppError::new(code);
            if let Some(plain) = plain_message(&err) {
                error = error.with("because", plain);
            }
            if ended == Ended::Error {
                return Err(error);
            }
            Ok(Outcome {
                answer: serde_json::json!({ "code": code }),
                log: {
                    let mut log = log;
                    log.push(error.code.clone());
                    log
                },
                ended,
                elapsed,
                waits: 0,
            })
        }
    }
}

#[cfg(test)]
mod tests;
