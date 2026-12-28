//! Shared shapes and checks for the platform's own actions.

use serde::Deserialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::{self, Role};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ById {
    pub(super) id: String,
}

/// Asked rather than done, when the owner put a tier on this subject: the
/// request waits in the approvers' inbox and the change runs when it is
/// approved. None when no tier covers it, and the caller does the work.
pub(super) async fn asked_first(
    ctx: &Ctx,
    subject: &'static str,
    person: &identity::User,
    action: &'static str,
    input: serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    if !crate::approval::applies(ctx.handle(), subject, None, rust_decimal::Decimal::ZERO).await? {
        return Ok(None);
    }
    let request = crate::approval::ask(
        ctx,
        crate::approval::Asking {
            subject,
            transition: None,
            about: Some(&person.id),
            amount: None,
            action,
            input,
        },
    )
    .await?;
    Ok(Some(crate::approval::waiting_answer(
        ctx,
        &request,
        serde_json::json!({ "id": person.id, "email": person.email }),
    )))
}

pub(super) fn guard_authority(
    ctx: &Ctx,
    target: &identity::User,
    granting: Option<Role>,
) -> Result<()> {
    // A delegation does not reach the owner it names (spec 149). This comes
    // before the rule that only an owner may change an owner, so a caller who
    // carries a delegation meets this code. That rule stays for every other
    // owner, because the role did not change.
    if ctx
        .principal()
        .delegation
        .as_ref()
        .is_some_and(|held| held.owner == target.id)
    {
        return Err(AppError::forbidden("identity.delegation_spares_the_owner"));
    }
    let target_is_owner = target.role().ok() == Some(Role::Owner);
    let makes_an_owner = granting == Some(Role::Owner);
    if (target_is_owner || makes_an_owner) && ctx.role() != Role::Owner {
        return Err(AppError::forbidden("action.not_allowed")
            .with("because", "only an owner may change an owner"));
    }
    Ok(())
}

/// Who may make a way into an account: a fresh code or a new password is
/// signing in as them. Beside the owner's own rule above, an account an owner
/// gave more than its role is let in again by an owner alone, or a manager
/// could open the authority that was lent to a colleague.
pub(crate) fn guard_way_in(ctx: &Ctx, target: &identity::User) -> Result<()> {
    guard_authority(ctx, target, None)?;
    let given_more = target.added.as_ref().is_some_and(|added| !added.is_empty())
        || target
            .delegation
            .as_ref()
            .is_some_and(|held| identity::still_holds(held, ctx.now()));
    if given_more && ctx.role() != Role::Owner && ctx.principal().user != target.id {
        return Err(AppError::forbidden("action.not_allowed").with(
            "because",
            "only an owner may let in somebody an owner gave more than their role",
        ));
    }
    Ok(())
}

pub(super) fn guard_passkey_authority(ctx: &Ctx, target: &identity::User) -> Result<()> {
    if ctx.principal().user == target.id {
        return Err(AppError::forbidden("action.not_allowed").with(
            "because",
            "use your own passkey management for your own keys",
        ));
    }
    guard_authority(ctx, target, None)?;
    if ctx.role() == Role::Manager && target.role().ok() == Some(Role::Manager) {
        return Err(AppError::forbidden("action.not_allowed")
            .with("because", "a manager may not manage a peer's passkeys"));
    }
    Ok(())
}

/// The one rule about a password this product keeps: long enough to be worth
/// having. Not a pattern of symbols nobody remembers, which is how people end
/// up writing them down.
pub(super) async fn guard_password(handle: &crate::db::Handle, password: &str) -> Result<()> {
    crate::password::check(handle, password).await
}

/// A person's address and name, hidden in the chain on every action that
/// changes an account (spec 014): the chain cannot forget, so it names the
/// account by the id beside them, and a deleted account leaves no address
/// behind in what others did to it.
pub(super) const PERSON: &[&str] = &["email", "name"];

pub(super) fn read<T: serde::de::DeserializeOwned>(input: serde_json::Value) -> Result<T> {
    serde_json::from_value(input).map_err(|err| {
        tracing::debug!(error = %err, "an identity call was not shaped as expected");
        AppError::new("action.bad_input")
    })
}

pub(super) fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|err| {
        tracing::error!(error = %err, "an identity result could not be serialised");
        AppError::internal("action.bad_output")
    })
}
