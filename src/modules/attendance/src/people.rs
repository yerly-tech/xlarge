//! The people attendance is about: those who sign in to this workspace.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Listing, Page};

use crate::model::Pickable;

/// A person of this workspace, by address or account id.
pub async fn person(handle: &Handle, named: &str) -> Result<String> {
    let named = named.trim().trim_start_matches("app_user:");
    let found = if named.contains('@') {
        xlarge_platform::identity::get_user(handle, named).await
    } else {
        xlarge_platform::identity::get_by_id(handle, named).await
    };
    match found {
        Ok(user) if user.state != "deleted" => Ok(user.id),
        _ => Err(AppError::not_found("attendance.no_such_person")
            .with("person", named)
            .on_field("person")),
    }
}

/// A correction or balance can name someone whose work is over.
pub async fn people(handle: &Handle, page: &Page, work: bool) -> Result<Listing<Pickable>> {
    let listing = if work {
        xlarge_platform::identity::people_for_work(handle, page).await?
    } else {
        xlarge_platform::identity::list_users_page(handle, page).await?
    };
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Pickable {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}
