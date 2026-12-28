//! A workspace's own scripts (spec 135, ADR 0042): Rhai inside the server,
//! with a hard sandbox, so no module builds the engine.
//!
//! **What a script can reach is `call` and its own values.** No files, no
//! network, no clock, no randomness, no `eval`, no `import`. Limits on
//! operations, string/array/map size, wall time, call depth and registry
//! calls sit on the engine; a run past any is stopped with a plain code.

mod engine;
mod product;
mod runs;

pub use engine::{
    ARRAY_MAX, CALL_DEPTH, Call, Ended, Limits, MAP_MAX, MOST_CALLS, MOST_OPERATIONS, Now, Outcome,
    STRING_MAX, WALL_SECS, digest, run, stopped_clock, version_digest,
};
pub use product::{
    Build, COMPANIES, SUBJECTS, definitions, know, offered, run_narrow, set_offered, subscriber,
};
