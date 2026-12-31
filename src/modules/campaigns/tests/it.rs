//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod company;
mod mailing;
mod pass;
mod rules;
mod trial;

/// Thirty days from today, as a person types a moment. What is kept until a
/// day written down here is refused once that day is past.
fn a_day_to_come() -> String {
    let day = chrono::Utc::now().date_naive() + chrono::Days::new(30);
    format!("{day}T00:00")
}
