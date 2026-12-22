use std::sync::OnceLock;

use crate::context::Ctx;

use super::{DEPTH, GUARD};

static CALLED: OnceLock<crate::egress::Egress> = OnceLock::new();

/// A test's stand-in for webhook calls. The first one wins, for this process.
pub fn stand_in(egress: crate::egress::Egress) -> bool {
    CALLED.set(egress).is_ok()
}

pub(super) fn egress() -> crate::egress::Egress {
    CALLED.get().cloned().unwrap_or_else(crate::egress::current)
}

pub(super) async fn armed(ctx: &Ctx) -> bool {
    match crate::schema::definitions_version(ctx.handle(), "identity").await {
        Ok(Some(version)) => version >= 74,
        _ => false,
    }
}

pub(super) fn current_depth() -> u32 {
    DEPTH.try_with(|depth| *depth).unwrap_or(0)
}

pub(super) fn current_guard() -> Vec<String> {
    GUARD.try_with(|ids| ids.clone()).unwrap_or_default()
}
