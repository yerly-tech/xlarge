//! Kinds of business a build brings with its own code, beside the fifteen
//! the presets declare (spec 207 step 1.2).
//!
//! A preset kind is a list of modules and nothing else. A kind a vertical
//! brings also sows its own starting rows, keeps its own modules from other
//! workspaces, and puts its own day into a demo. The workspace, the demo and
//! the server ask this set for that, as they ask `extras` for modules, so none
//! of them names a vertical. The community build brings none (spec 207 step
//! 2.5: the laboratory left for its own repository); a vertical's binary
//! installs its own before it serves (`install`, then `serve_with`).

use std::sync::OnceLock;

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;

use crate::extras::BoxFuture;

/// What a kind answers with: its key and the modules it wants. Named here so
/// a vertical built outside this workspace implements [`OwnKind`] with the
/// server library alone (spec 207 step 2.3).
pub use xlarge_vertical_presets::Preset;

/// The kinds a workspace may be made as and the bundles an owner may switch
/// on, with what the installed kinds add: what a vertical outside this
/// workspace reads back to see its kind and bundles reached the workspace
/// (spec 207 step 2.3). The workspace's own, not a second list.
pub use crate::workspace::{bundles as offered_bundles, kinds as offered_kinds};

/// One kind a vertical brings, as the server asks for it.
pub trait OwnKind: Send + Sync + 'static {
    /// Its key and the modules a workspace of this kind wants.
    fn preset(&self) -> Result<Preset>;

    /// The note a workspace of this kind keeps once its rows are sown, so a
    /// workspace restored from its takeout is still this kind.
    fn sown(&self) -> &'static str;

    /// The menu group of this kind's own modules: no workspace of another
    /// kind, and none made as no kind, is given them unless it names them.
    fn group(&self) -> &'static str;

    /// Remember that a workspace was made as this kind, and sow its starting
    /// rows where its modules are there to take them, once ever.
    fn sow<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<()>>;

    /// The front page's button, a dictionary code.
    fn button(&self) -> String;

    /// The bundles the kind brings, and its modules added to the core's
    /// bundles under the same key (spec 207 step 2.2): the workspace merges
    /// them with the core's (`workspace::bundles`). None unless the kind
    /// declares some.
    fn bundles(&self) -> Result<Vec<Preset>> {
        Ok(Vec::new())
    }

    /// The kind's own words in one language, merged with the shell's: its
    /// menu group's name, its button and how the front page offers it (spec
    /// 207 step 2.1). A TOML dictionary, like a module's; none unless the
    /// kind has words of its own.
    fn dictionary(&self, language: &str) -> &'static str {
        let _ = language;
        ""
    }

    /// The picture beside the kind's first highlight, one the client draws.
    fn mark(&self) -> &'static str;

    /// What a demo workspace of this kind is called.
    fn demo_name(&self) -> &'static str;

    /// Whether a trial of this kind, on a build that carries enterprise, turns
    /// every enterprise app of the build on (spec 145).
    fn trial_takes_enterprise(&self) -> bool {
        false
    }

    /// A day's work, put into a new demo workspace through the product's own
    /// actions, with the visitor's session and address (spec 011). Nothing
    /// unless the kind has a day to show.
    fn a_day<'a>(
        &'a self,
        db: &'a Db,
        store: &'a Store,
        key: &'a TenantId,
        visitor: &'a str,
        visitor_email: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        let _ = (db, store, key, visitor, visitor_email);
        Box::pin(async { Ok(()) })
    }
}

static INSTALLED: OnceLock<Vec<&'static dyn OwnKind>> = OnceLock::new();

/// Remember the kinds for this process, before anything asks for them. A
/// second call, or one after the first question, is ignored.
pub fn install(kinds: &'static [&'static dyn OwnKind]) {
    let _ = INSTALLED.set(kinds.to_vec());
}

/// The kinds this build brings with its own code, in the order the front page
/// offers them: those a binary installed, none in the community build.
pub fn all() -> &'static [&'static dyn OwnKind] {
    INSTALLED.get_or_init(Vec::new).as_slice()
}

/// The kind a vertical brings under this key, if any.
pub fn own(key: &str) -> Option<&'static dyn OwnKind> {
    all()
        .iter()
        .copied()
        .find(|kind| kind.preset().is_ok_and(|preset| preset.key == key))
}

/// Whether a module belongs to the own group of a kind this build brings.
pub fn in_an_own_group(group: &str) -> bool {
    all().iter().any(|kind| kind.group() == group)
}

/// The refusal for a kind this build does not know, naming the ones it does.
pub fn no_such(key: &str) -> AppError {
    let known = crate::workspace::kinds()
        .map(|kinds| {
            kinds
                .into_iter()
                .map(|kind| kind.key)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    AppError::new("tenant.no_such_vertical")
        .with("vertical", key)
        .with("known", known)
}

/// Only installed kinds promise that every named module ships today.
/// Core presets can also name modules on the roadmap.
pub fn validate(manifests: &[xlarge_platform::manifest::ModuleManifest]) -> Result<()> {
    for kind in all() {
        let preset = kind.preset()?;
        for module in preset.modules {
            if !manifests.iter().any(|m| m.key == module) {
                return Err(AppError::new("server.kind_missing_module")
                    .with("kind", preset.key)
                    .with("module", module));
            }
        }
    }
    Ok(())
}
