//! A workspace as a connector (spec 036, ADR 0035): an agent outside this
//! product — Claude at claude.ai, Claude Code on somebody's machine — signs a
//! person of the workspace in through OAuth and calls the workspace's actions
//! as that person, over MCP.
//!
//! Every piece is kept in the workspace's own database:
//!
//! - **The owner's switch** (`connector_setting`): closed until the owner opens
//!   it, and how much of an answer reaches the agent — masked, the default, or
//!   whole. The server's own setting comes first: a server started without the
//!   connector answers none of this (`configure`).
//! - **A program** (`oauth_client`) registers itself (RFC 7591) and holds no
//!   secret; it proves itself with PKCE at every code.
//! - **A request** (`oauth_request`) waits ten minutes for its person, who
//!   signs in with the product's own sign-in, its second step included, and
//!   agrees or refuses on the product's own screen.
//! - **A connector** (`connector`) is one person's consent to one program, under
//!   lendings of theirs (ADR 0013): `agents.reading` (the scope `xl.read`),
//!   and `<module>.agent_writes` for each module they ticked of those the
//!   program asked to write in (`xl.write.<module>`, spec 211). Its access
//!   token is an agent's session that names it, an hour long; its refresh
//!   token is spent at its first use and hands out the next.
//!   Disconnecting it ends both at once. It is never more than its person was
//!   on the day they agreed, nor more than they are; one agreed to in a session
//!   somebody else could have opened ends when the account is given more
//!   (`docs/platform-auth.md`).
//!
//! Every call the agent makes goes through the registry as the person, holding
//! the lending, and the chain names the person, that an agent acted, the
//! lending and the connector. What it is answered is masked here
//! (`shown_to_the_agent`) at the owner's level.
//!
//! Each "once" in here — a request answered, a code spent, a refresh token
//! spent — is one statement that writes the one record it is about and says
//! whether it did, so two at once collide on that record and the one run again
//! finds it already done (ADR 0014).

use std::sync::OnceLock;

use crate::error::{AppError, Result};

/// The set a person lends a connector unless they choose another: every read
/// they may make, and nothing that writes (`Registry::lend_reading`).
pub const READING: &str = "agents.reading";

/// The reads the reading set leaves out, by the start of their names:
/// the machinery of trust — lendings and models, keys and hooks, the chain,
/// erasure, signing in, a ticket to listen with — a person's conversations
/// with the team, which no model reads at any level, and asking the
/// workspace's own model, which an agent outside has no business spending.
pub const NEVER_LENT: [&str; 11] = [
    "agents.",
    "apikeys.",
    "webhooks.",
    "audit.",
    "chain.",
    "erasure.",
    "support.",
    "auth.",
    "identity.",
    "notify.ticket",
    "help.ask",
];

/// The scope that lends the reading set (spec 211): what a program is given
/// when it asks for none, as it was before scopes.
pub const READ_SCOPE: &str = "xl.read";
/// The start of a module's write scope: `xl.write.crm` lends `crm.agent_writes`.
pub const WRITE_SCOPE: &str = "xl.write.";
/// How many writes an hour a module's write lending allows, and for how many
/// days it holds. Fewer than the reads: a write changes something.
pub const WRITING_RATE: i64 = 120;
pub const WRITING_DAYS: i64 = 30;

/// The scope a lent set is named by to a program (spec 211, question 1:
/// scopes are names of lending sets): `xl.read` for reading,
/// `xl.write.<module>` for a module's writes, and any other set by its own
/// name, as a connector agreed before scopes may hold.
pub fn scope_of(rights: &str) -> String {
    if rights == READING {
        return READ_SCOPE.to_string();
    }
    match rights
        .strip_suffix(crate::lending::AGENT_WRITES)
        .and_then(|module| module.strip_suffix('.'))
    {
        Some(module) if crate::lending::is_agent_writes(rights) => format!("{WRITE_SCOPE}{module}"),
        _ => rights.to_string(),
    }
}

/// The set a scope lends, when this build has it.
pub fn rights_of(scope: &str) -> Option<String> {
    let rights = if scope == READ_SCOPE {
        READING.to_string()
    } else {
        let module = scope.strip_prefix(WRITE_SCOPE)?;
        if module.is_empty() || module.contains('.') {
            return None;
        }
        crate::lending::agent_writes_of(module)
    };
    crate::lending::catalog()
        .contains_key(&rights)
        .then_some(rights)
}

/// Every scope this build offers, as both metadata documents list them:
/// reading, then one write scope per module that has writes to lend.
pub fn scopes_supported() -> Vec<String> {
    let mut scopes = vec![READ_SCOPE.to_string()];
    scopes.extend(
        crate::lending::catalog()
            .keys()
            .filter(|name| crate::lending::is_agent_writes(name))
            .map(|name| scope_of(name)),
    );
    scopes
}

/// The scopes a program asked for, checked: space-separated (RFC 6749 §3.3),
/// each one this build offers, none twice. None asked is reading, as before
/// scopes. One this build does not offer is `oauth.invalid_scope`, never
/// quietly dropped.
pub fn asked_scopes(scope: Option<&str>) -> Result<Vec<String>> {
    let mut scopes: Vec<String> = Vec::new();
    for one in scope
        .unwrap_or_default()
        .split(' ')
        .filter(|one| !one.is_empty())
    {
        if rights_of(one).is_none() {
            return Err(AppError::new("oauth.invalid_scope").with("scope", one));
        }
        if !scopes.iter().any(|known| known == one) {
            scopes.push(one.to_string());
        }
    }
    if scopes.is_empty() {
        scopes.push(READ_SCOPE.to_string());
    }
    Ok(scopes)
}

/// How long a request waits for its person.
pub const REQUEST_MINUTES: i64 = 10;
/// How long a code handed back through the browser lives.
pub const CODE_SECONDS: i64 = 60;
/// How long an access token lives. An hour, so a connector ended or a person
/// gone is felt within the hour even by a token nobody asks about again.
pub const ACCESS_MINUTES: i64 = 60;
/// How long a refresh token lives unused.
pub const REFRESH_DAYS: i64 = 30;
/// How many programs a workspace keeps waiting for somebody's consent: a
/// stranger's registration costs a row, and the server's sweeper clears one
/// nobody consented to within a day.
pub const MOST_WAITING_CLIENTS: i64 = 200;

/// What this server offers, said once at boot.
#[derive(Debug, Clone, Default)]
pub struct Server {
    /// Whether this server answers a connector at all. Off unless its
    /// operator says so: the hosted service keeps it closed until the lawyer's
    /// word (A28), the demo opens it.
    pub open: bool,
    /// The domain a server that serves many workspaces answers under, so a
    /// workspace's address can be said on its owner's screen.
    pub domain: Option<String>,
    /// The port, said in an address only on this machine (`localhost`).
    pub port: u16,
    /// Whether this is the hosted service (`XLARGE_PLANS=on` or a free
    /// list): a special category of personal data stays closed to every
    /// connector here until the lawyer approves (spec 211 §6, Question 4).
    pub hosted: bool,
}

static SERVER: OnceLock<Server> = OnceLock::new();

/// Say what this server offers. Once: a second call is ignored, so every test
/// fixture may say it.
pub fn configure(server: Server) {
    let _ = SERVER.set(server);
}

/// What this server offers; nothing when it was never said.
pub fn server() -> Server {
    SERVER.get().cloned().unwrap_or_default()
}

/// Whether a host is this machine's, where an address is `http` and carries
/// its port. Everywhere else a workspace is reached over `https` at an edge.
pub fn is_this_machine(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    // A caller writes this header. `evil.example/.localhost` ends like a name
    // of this machine, and in an address it is another's.
    let plain = name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_'));
    name == "localhost"
        || (plain && name.ends_with(".localhost"))
        || name == "127.0.0.1"
        || name == "[::1]"
}

/// The origin a request reached this workspace at, from its host: what the
/// connector's metadata names as its issuer and its resource.
pub fn origin_of(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    let scheme = if is_this_machine(&host) {
        "http"
    } else {
        "https"
    };
    format!("{scheme}://{host}")
}

/// The address an agent is given for this workspace, when this server can say
/// it: one that serves many workspaces under a domain. A server for one
/// workspace is reached at whatever address its operator gave it.
pub fn address_of(tenant: &str) -> Option<String> {
    let server = server();
    let domain = server.domain?;
    let mut host = format!("{}.{domain}", tenant.replace('_', "-"));
    if is_this_machine(&host) && server.port != 0 {
        host = format!("{host}:{}", server.port);
    }
    Some(format!("{}/mcp", origin_of(&host)))
}

mod actions;
mod clients;
mod consent;
mod masking;
mod setting;
mod tokens;

pub use actions::*;
pub use clients::*;
pub use consent::*;
pub use masking::*;
pub use setting::*;
pub use tokens::*;

#[cfg(test)]
use clients::may_be_sent_back_to;
pub(crate) use tokens::held;

#[cfg(test)]
mod tests;
