//! The one way a query leaves a handle, and the modules it may be closed to.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Deref;

use surrealdb::method::Query;

use super::*;

/// A connection, as one call holds it. Every write a module makes, its own or
/// one it asked another module for through `published`, a hook or an event,
/// is a text sent from here, so what a call may not write is refused here once
/// rather than in each of the functions modules offer one another.
#[derive(Clone)]
pub struct Conn {
    shared: Arc<Surreal<Any>>,
    closed: Option<Arc<Closed>>,
    // Only this call's handle carries its origin. Never set a session variable
    // on the pooled connection shared with other requests.
    pub(super) event_origin: Arc<Vec<String>>,
    // The initiator is independent of the ordered contributor list.
    pub(crate) approval_chain: Arc<Vec<String>>,
    pub(crate) triggered_by: Option<String>,
    pub(crate) unknown_origin: bool,
}

/// What one call may not write, and the call, for the refusal.
struct Closed {
    action: String,
    modules: BTreeSet<String>,
}

impl From<Arc<Surreal<Any>>> for Conn {
    fn from(shared: Arc<Surreal<Any>>) -> Self {
        Self {
            shared,
            closed: None,
            event_origin: Default::default(),
            approval_chain: Default::default(),
            triggered_by: None,
            unknown_origin: false,
        }
    }
}

impl Deref for Conn {
    type Target = Arc<Surreal<Any>>;

    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

impl Conn {
    /// The connection itself, with nothing closed: what outlives the call.
    pub(super) fn shared(&self) -> Arc<Surreal<Any>> {
        self.shared.clone()
    }

    /// Another connection, closed to what this one is closed to.
    pub(super) fn over(&self, shared: Arc<Surreal<Any>>) -> Self {
        Self {
            shared,
            closed: self.closed.clone(),
            event_origin: self.event_origin.clone(),
            approval_chain: self.approval_chain.clone(),
            triggered_by: self.triggered_by.clone(),
            unknown_origin: self.unknown_origin,
        }
    }

    /// The same connection, for one call that may not write in `modules`.
    pub(super) fn closed_to(&self, action: &str, modules: BTreeSet<String>) -> Self {
        let closed = (!modules.is_empty()).then(|| {
            Arc::new(Closed {
                action: action.to_string(),
                modules,
            })
        });
        Self {
            shared: self.shared.clone(),
            closed,
            event_origin: self.event_origin.clone(),
            approval_chain: self.approval_chain.clone(),
            triggered_by: self.triggered_by.clone(),
            unknown_origin: self.unknown_origin,
        }
    }

    /// The driver's own `query`. A text that writes in a module this call is
    /// closed to is not sent: the refusal is thrown in its place, so whoever
    /// asked reads it where they read every other refusal of the database.
    pub fn query<'c>(&'c self, text: impl Into<Cow<'c, str>>) -> Query<'c, Any> {
        let text = text.into();
        match self
            .closed
            .as_ref()
            .and_then(|closed| closed.refusal(&text))
        {
            Some(refusal) => self.shared.query(refusal),
            None if text.contains("$event_origin") => {
                let query = self.shared.query(text);
                query
                    .bind(("event_origin", self.event_origin.as_ref().clone()))
                    .bind(("event_approvals", self.approval_chain.as_ref().clone()))
                    .bind(("event_trigger", self.triggered_by.clone()))
                    .bind(("event_origin_unknown", self.unknown_origin))
            }
            None => self.shared.query(text),
        }
    }
}

impl Closed {
    fn refusal(&self, text: &str) -> Option<String> {
        let tables = crate::surql::written_tables(text);
        let module = match crate::entitlement::owner_among(&tables, &self.modules) {
            Ok(owner) => owner?,
            // The door asked for the grants with the same list, so a request
            // does not get this far without it.
            Err(err) => {
                tracing::error!(code = err.code, "whose a table is could not be read");
                return None;
            }
        };
        tracing::warn!(
            action = self.action,
            module,
            "refused: a write in a module that is read-only"
        );
        let thrown = serde_json::json!({
            "code": crate::error::READ_ONLY,
            "params": {
                "action": self.action,
                "module": module,
                "app": format!("{module}.module_name"),
            },
        })
        .to_string()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
        // As many as the text had statements: an answer read by its place is
        // the refusal, never an empty one.
        let places = crate::surql::statements(text).len().max(1);
        Some(format!("THROW '{thrown}';").repeat(places))
    }
}
