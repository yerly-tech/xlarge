//! What a module may know about the platform's own tables, without reading them.
//!
//! Contract rule 10 holds for the platform as it does for any owner: a module
//! reaches `app_user` only through a field the platform publishes
//! (`app_user.email`, in `module.toml`) or through a lookup here. So a module
//! asking "who can sign in here?" gets exactly that answer, and never the row —
//! no role, no password hash, no counters.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::Result;
use crate::page::{Cursor, Listing, Page, SortKey, Source};

/// An account, as much of it as a module needs to say whose it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct Account {
    pub id: String,
    pub email: String,
    /// The account's own name. A label for the account and nothing more: the
    /// name a module shows for a person is the module's (an employee's card).
    pub label: String,
    /// `invited` or `active`: an account that is closed cannot sign in and is
    /// not in this list.
    pub state: String,
}

const ACCOUNT_FIELDS: &str = "record::id(id) AS id, email, name AS label, state";

/// Restrict a staff picker by its optional `user` link before paging.
/// Keep the account table and its company membership inside the platform.
pub async fn staff_filter(
    handle: &Handle,
    needs_account: bool,
    filter: &mut Vec<&'static str>,
    binds: &mut Vec<(&'static str, serde_json::Value)>,
) -> Result<()> {
    if needs_account {
        filter.push("user != NONE");
    }
    filter.push("user = NONE OR user IN (SELECT VALUE id FROM app_user WHERE state IN ['invited', 'active'])");
    if let Some(companies) = crate::identity::people_scope(handle).await? {
        filter.push("user = NONE OR user IN (SELECT VALUE user FROM company_member WHERE record::id(company) IN $xl_companies)");
        binds.push(("xl_companies", serde_json::Value::from(companies)));
    }
    Ok(())
}

/// A page of the accounts that can sign in here, by e-mail, leaving out the
/// ones the caller names.
///
/// The leaving-out happens in the query rather than after it, so a page is
/// full even when most accounts are left out: filtering a page after reading it
/// hands back a short page, and a short page reads as the end of the list.
pub async fn accounts_that_can_sign_in(
    handle: &Handle,
    page: &Page,
    except: Vec<String>,
) -> Result<Listing<Account>> {
    let mut filter = vec![
        "state IN ['invited', 'active']",
        "record::id(id) NOT IN $except",
    ];
    // By address or by name (spec 008).
    if page.searched().is_some() {
        filter.push(
            "fn::fold_key(email) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(name) CONTAINS fn::fold_key($query)",
        );
    }
    let mut binds = vec![(
        "except",
        serde_json::Value::Array(except.into_iter().map(serde_json::Value::String).collect()),
    )];
    binds.extend(page.query_binds());
    crate::page::read(
        handle,
        Source {
            table: "app_user",
            fields: ACCOUNT_FIELDS,
            order_by: "email",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |row: &Account| Cursor::at(row.email.clone(), row.id.clone()),
    )
    .await
}
