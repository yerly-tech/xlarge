//! Scripts as rows, drafts, approvals and runs (spec 135 and 136).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;
use xlarge_platform::identity::Role;
use xlarge_platform::registry::Registry;

use crate::engine::{Call, Now};
use crate::runs::inside_a_run;

mod actions;
mod drafts;
mod events;
mod run;

pub use actions::{COMPANIES, SUBJECTS, definitions};
pub use events::subscriber;
pub use run::run_narrow;

const ADMIN: &str = "scripts.admin";
const WRITE: &str = "scripts.write";
const CONFIGURE: &str = "scripts.configure";

static OFFERED: AtomicBool = AtomicBool::new(false);
static BUILD: OnceLock<Build> = OnceLock::new();

/// Whether this server offers scripts: `XLARGE_SCRIPTS=on`. Off by default.
pub fn offered() -> bool {
    OFFERED.load(Ordering::Relaxed)
}

pub fn set_offered(on: bool) {
    OFFERED.store(on, Ordering::Relaxed);
}

fn here() -> Result<()> {
    if offered() {
        Ok(())
    } else {
        Err(AppError::not_found("scripts.off"))
    }
}

/// The registry of this build, so a script's `call` reaches the same door.
pub struct Build {
    pub registry: fn() -> Result<Registry>,
    /// What a run's two seconds are read from: `Instant::now` on a server,
    /// `stopped_clock` in a test that is not about them.
    pub now: Now,
}

/// Remember the registry even when scripts are switched off. The stage robot
/// (spec 174) runs through this door whether or not the owner may write
/// scripts. The first call wins; a later one with the same registry is a no-op.
pub fn know(build: Build) -> bool {
    BUILD.set(build).is_ok()
}

fn build() -> Result<&'static Build> {
    BUILD
        .get()
        .ok_or_else(|| AppError::internal("scripts.no_build"))
}

fn registry() -> Result<Registry> {
    (build()?.registry)()
}

fn owner(ctx: &Ctx) -> Result<()> {
    if ctx.role() == Role::Owner {
        Ok(())
    } else {
        Err(AppError::forbidden("scripts.not_the_owner"))
    }
}

fn out<T: Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// What a script's `call` reaches. The action runs as a task of the server's
/// runtime, where a request's action runs, and the script's thread only waits
/// for it. Driven on that thread, the action's own frames sat on the
/// interpreter's stack, and how deep they go is the action's affair: no cap of
/// the engine bounds it. In a plain debug build with the database in the
/// process they went past the 2 MiB that thread had then, and a thread that
/// runs out of stack takes the whole process with it.
struct Door {
    handle: tokio::runtime::Handle,
    ctx: Ctx,
    registry: Registry,
    depth: u32,
}

impl Call for Door {
    fn allowed(&self, action: &str) -> std::result::Result<(), String> {
        match self.registry.authorize(&self.ctx, action) {
            Ok(def) if self.ctx.principal().is_script() && def.confirm => {
                Err("scripts.needs_the_person".into())
            }
            Ok(_) => Ok(()),
            Err(err) => Err(match err.code.as_str() {
                "scripts.not_granted" | "action.not_allowed" => "scripts.not_granted".into(),
                "scripts.needs_the_person" => "scripts.needs_the_person".into(),
                other => other.to_string(),
            }),
        }
    }

    fn call(
        &self,
        action: &str,
        input: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, String> {
        let ctx = self.ctx.clone();
        let registry = self.registry.clone();
        let depth = self.depth;
        let action = action.to_string();
        let running = self.handle.spawn(inside_a_run(async move {
            event::as_script_depth(depth, registry.call(&ctx, &action, input)).await
        }));
        let answer = match self.handle.block_on(running) {
            Ok(answer) => answer,
            // An action that panics ends the run, as it did on this thread.
            Err(join) if join.is_panic() => std::panic::resume_unwind(join.into_panic()),
            // The server is going down under the run.
            Err(_) => return Err("scripts.stopped".to_string()),
        };
        answer.map_err(|err| match err.code.as_str() {
            // The engine classifies these two by kind. A script that
            // throws the same words stays an error. A confirm is its own
            // refusal, not "not granted" and not a script error.
            "scripts.not_granted" | "action.not_allowed" => "scripts.not_granted".to_string(),
            "scripts.needs_the_person" => "scripts.needs_the_person".to_string(),
            _ => err.code,
        })
    }
}

#[cfg(test)]
use crate::engine::{Ended, Limits, run, version_digest};
#[cfg(test)]
use drafts::grants_of;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use xlarge_platform::registry::{ActionDef, ActionKind};

#[cfg(test)]
mod tests;
