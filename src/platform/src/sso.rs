//! Single sign-on for a workspace (spec 074): its people sign in with their
//! company's own account, at any OpenID Connect provider — Google Workspace,
//! Microsoft Entra ID, a Keycloak of their own.
//!
//! The owner connects one provider: its issuer, the client id and secret the
//! provider gave them, a name for the button and the e-mail domains it may
//! sign in. The provider's published configuration is read once, then, and
//! kept. The secret is sealed under the server's sealing key (spec 035) in a
//! table no takeout carries, and nothing ever answers it back.
//!
//! A sign-in is the authorization code flow with PKCE (S256), a `state` spent
//! once within ten minutes and a `nonce`. Until it comes back, it is kept by
//! the tab that started it, sealed under the server's key, and nowhere else:
//! starting one writes nothing, and only that tab can finish it. The ID token is checked against the
//! provider's published keys, the algorithm taken from the key and never from
//! the token; its issuer, audience, times, nonce and `email_verified`; and the
//! address must be an allowed domain's and an account this workspace already
//! has. Nobody is made by signing in. The first sign-in binds the account to
//! the provider's subject, and from then on that subject, and no address,
//! opens it (the company's condition 2).
//!
//! Every call to the provider goes through the egress check (`egress.rs`):
//! `https` only, the name resolved once and every address it gives refused
//! when it points inside, the connection made to the address checked, no
//! redirect followed, a time limit and a size limit (condition 1). The browser
//! only ever returns to the workspace's own address, which the product says
//! and no request does.
//!
//! The secret, the code, the tokens and the provider's answer are never
//! logged, written to the chain, answered to a client or carried in a takeout.

pub mod fake;

use std::sync::OnceLock;

use crate::db::TenantId;
use crate::error::AppError;

/// Where the provider sends the browser back to, under the workspace's own
/// address. The client reads the code and the `state` there.
pub const RETURN_PATH: &str = "/sso";
/// How long a sign-in may take between leaving for the provider and coming
/// back.
pub const FLOW_MINUTES: i64 = 10;
/// How far the provider's clock may be from this server's, either way.
pub const LEEWAY_SECONDS: i64 = 120;
/// How long the provider's keys are used before they are asked for again.
pub const KEYS_FRESH_MINUTES: i64 = 60;
/// How often, at the most, the provider is asked for its keys: for a key it
/// did not have a moment ago, or when the ones kept are old (condition 4).
pub const ASK_EVERY_MINUTES: i64 = 1;
/// How long keys fetched once still open a sign-in while the provider does
/// not answer; after that, nothing is signed in with them (condition 4).
pub const KEYS_OUTLIVE_HOURS: i64 = 24;
/// The most domains one provider may sign in.
pub const MOST_DOMAINS: usize = 20;

/// What the product says about single sign-on, once at boot (the door, from
/// the product it serves).
#[derive(Clone, Copy)]
pub struct Served {
    /// The workspace's own address, `https://acme.lab.example`, which the
    /// provider sends the browser back to; `None` where the server does not
    /// know it, and then no single sign-on is offered.
    pub returns_to: fn(&TenantId) -> Option<String>,
}

static SERVED: OnceLock<Served> = OnceLock::new();

/// Say it. Once: a second call is ignored, so every test fixture may say it.
pub fn serve(served: Served) {
    let _ = SERVED.set(served);
}

/// The address the provider sends the browser back to, for this workspace.
pub fn return_address(tenant: &TenantId) -> Option<String> {
    let base = SERVED
        .get()
        .and_then(|served| (served.returns_to)(tenant))?;
    let base = base.trim().trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    Some([base, RETURN_PATH].concat())
}

/// A refusal at the door, by the check that refused it. The person is told
/// the same thing whichever it was (`auth.single_sign_on_refused`); the log
/// and the chain say which, and never the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused(pub &'static str);

impl Refused {
    pub fn check(self) -> &'static str {
        self.0
    }
}

impl From<Refused> for AppError {
    fn from(_: Refused) -> Self {
        AppError::unauthorized("auth.single_sign_on_refused")
    }
}

fn refused(check: &'static str) -> Refused {
    tracing::info!(check, "a single sign-on was refused");
    Refused(check)
}
mod actions;

/// The providers' published keys, kept for the whole process by the address
/// they are published at (the company's condition 4): asked for
/// again at most once in `ASK_EVERY_MINUTES`, whether for a key not seen yet
/// or because the ones kept are old; and when the provider does not answer,
/// the ones kept still used for `KEYS_OUTLIVE_HOURS` after they were fetched,
/// and then refused.
mod keys;
mod provider;
mod sign_in;
mod verify;

pub use actions::definitions;
pub use keys::forget as forget_keys;
pub use provider::{Provider, Shown, offered, shown};
pub use sign_in::{Back, Started, sign_in, start};

use sign_in::random_text;

#[cfg(test)]
use jsonwebtoken::Algorithm;
#[cfg(test)]
use jsonwebtoken::jwk::Jwk;
#[cfg(test)]
use provider::domains_of;
#[cfg(test)]
use verify::algorithm_of;

#[cfg(test)]
mod tests;
