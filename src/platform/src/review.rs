//! What a person read on an assistant's card, held to at the press (ADR 0033).
//!
//! A card can show what nobody typed: the price a line will be written at.
//! That is worked out when the card is made, and the world moves before the
//! press. So the card's key carries a digest of the whole answer of the read
//! behind the card (`[[reviews]]`), and a press runs inside [`pressed`] with
//! it. It is compared twice. The registry works the answer out again before
//! the action runs, for every action with a `[[reviews]]` entry. The action
//! then calls [`agree`] with the very values it is about to write, so nothing
//! can move between the check and the write.
//!
//! The digest is bound to one action: an action the pressed one calls on its
//! way is not compared with a card nobody saw.

use serde::Serialize;

use crate::error::{AppError, Result};

/// The refusal of a press on a card whose worked-out values have changed. The
/// client answers it with a fresh card.
pub const MOVED: &str = "agents.review_moved";

struct Seen {
    action: String,
    digest: String,
}

tokio::task_local! {
    static SEEN: Seen;
}

/// A digest of what a review's read answered.
pub(crate) fn digest(answer: &serde_json::Value) -> String {
    let mut digest = crate::identity::digest_of(&answer.to_string());
    digest.truncate(32);
    digest
}

/// Run `press`, a call of `action` a person made on a card that showed what
/// `digest` stands for.
pub async fn pressed<T>(action: &str, digest: &str, press: impl Future<Output = T>) -> T {
    let seen = Seen {
        action: action.to_owned(),
        digest: digest.to_owned(),
    };
    SEEN.scope(seen, press).await
}

/// What the person was shown for this action, when a card's press runs it.
pub(crate) fn seen(action: &str) -> Option<String> {
    SEEN.try_with(|seen| (seen.action == action).then(|| seen.digest.clone()))
        .ok()
        .flatten()
}

/// Whether a card's press is running this action.
pub fn is_pressed(action: &str) -> bool {
    seen(action).is_some()
}

pub fn moved() -> AppError {
    AppError::conflict(MOVED)
}

/// Refuse the write when the card showed something else. `now` is the answer
/// the action's review read gives, made of the values about to be written.
/// Nothing is compared when no card was pressed: a form or an outside agent
/// asked for whatever the module works out.
pub fn agree(action: &str, now: &impl Serialize) -> Result<()> {
    let Some(shown) = seen(action) else {
        return Ok(());
    };
    let now = serde_json::to_value(now).map_err(|_| AppError::internal("action.bad_output"))?;
    if digest(&now) == shown {
        Ok(())
    } else {
        Err(moved())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_pressed_action_is_held_to_its_card() {
        let shown = serde_json::json!({ "price": "42.50" });
        let now = serde_json::json!({ "price": "4250" });
        assert!(agree("book.sell", &now).is_ok(), "no card was pressed");
        pressed("book.sell", &digest(&shown), async {
            assert!(agree("book.sell", &shown).is_ok());
            assert_eq!(agree("book.sell", &now).expect_err("moved").code, MOVED);
            assert!(agree("book.other", &now).is_ok(), "another action's card");
        })
        .await;
    }
}
