//! What a person is told when the database goes away under their request.
//!
//! One place watches, and it watches an action: that is what somebody typing
//! waits for. It stands outside the workspace's turn, because taking a turn
//! already asks the database who is signed in.
//!
//! An upload, an export, a page and a connector's call are not watched. They
//! go on, and end when the driver answers them or at the door's own limit
//! (`guard`). What becomes of a watched action is written on
//! `Db::while_connected`.

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::http::{Api, ApiError};

pub(crate) async fn answered_when_lost(
    State(api): State<Api>,
    request: Request,
    next: Next,
) -> Response {
    if request.uri().path() != "/api/v1/action" {
        return next.run(request).await;
    }
    match api.db.while_connected(next.run(request)).await {
        Ok(response) => response,
        Err(err) => ApiError::from(err).into_response(),
    }
}
