//! The owner's own takeout of the whole workspace (spec 082): the screens'
//! actions, and the server's loop that makes what owners asked for.
//!
//! The rows and the file are the platform's (`xlarge_platform::takeout`): kept
//! outside the workspace's files, seven days. The download goes through the
//! door's file route (`printed.takeout`), which writes it in the chain before a
//! byte leaves. Only the owner asks, reads and downloads: a takeout is the
//! whole workspace, everybody's work in it included.

use serde::Deserialize;
use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::i18n::in_every_language;
use xlarge_platform::identity;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::outgoing::{self, Outgoing};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::takeout::{self, Takeout};
use xlarge_platform::wire::read;

use crate::background::next_beat;
use crate::serve::Stopping;

/// The owner alone, as `workspace.switch_on` is.
const OWNER: &str = "tenant.admin";

/// How often the server looks for a takeout to make. One is made at a time:
/// the database's text is held in memory while it is written, twice, as the
/// nightly takeout holds it.
const TICK_SECONDS: u64 = 15;

/// How the three languages of a subject line are joined.
const SUBJECT_JOIN: &str = " / ";

static OFFERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether this server offers owners their takeout: set once at start, from
/// `XLARGE_OWNER_TAKEOUTS`. Off, the menu has no entry for it, its actions
/// refuse, and nothing is made.
pub fn offered() -> bool {
    OFFERED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_offered(offered: bool) {
    OFFERED.store(offered, std::sync::atomic::Ordering::Relaxed);
}

/// Refused where the server does not offer it.
fn here() -> Result<()> {
    if offered() {
        Ok(())
    } else {
        Err(AppError::not_found("takeout.off"))
    }
}

#[derive(Deserialize)]
struct ById {
    id: String,
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "workspace.takeouts",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The owner's takeouts of the whole workspace, the newest first, and whether one may be asked for today",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { list(&ctx).await }),
        },
        ActionDef {
            name: "workspace.takeout_ask",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ask for a takeout of the whole workspace: made in the background, kept seven days, said on the bell and by mail; one a day",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { ask(&ctx).await }),
        },
        ActionDef {
            name: "workspace.takeout",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One of the owner's takeouts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    one(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.takeout_file",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A ready takeout, named for the file route that hands it over",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    file(&ctx, &asked.id).await
                })
            },
        },
    ]
}

/// The list, and whether the owner may ask today: not twice in the
/// workspace's day, and not while one is being made.
async fn list(ctx: &Ctx) -> Result<Value> {
    here()?;
    let takeouts = takeout::list(&ctx.platform().await?, ctx.tenant().as_str()).await?;
    let today = ctx.today().date.to_string();
    let may_ask = !takeouts
        .iter()
        .any(|one| one.day == today || matches!(one.state.as_str(), "waiting" | "making"));
    Ok(json!({
        "list": takeouts.iter().map(row).collect::<Vec<_>>(),
        "mayAsk": may_ask,
        "days": takeout::KEPT_DAYS,
    }))
}

async fn ask(ctx: &Ctx) -> Result<Value> {
    here()?;
    let asked = takeout::ask(
        &ctx.platform().await?,
        ctx.tenant().as_str(),
        &ctx.principal().user,
        &ctx.today().date.to_string(),
        ctx.now(),
    )
    .await?;
    Ok(row(&asked))
}

async fn one(ctx: &Ctx, id: &str) -> Result<Value> {
    here()?;
    let found = takeout::one(&ctx.platform().await?, ctx.tenant().as_str(), id).await?;
    Ok(row(&found))
}

/// What the export route reads to hand the file over: no rows, and the
/// takeout's id where a person's upload names its attachment.
async fn file(ctx: &Ctx, id: &str) -> Result<Value> {
    here()?;
    let found = takeout::one(&ctx.platform().await?, ctx.tenant().as_str(), id).await?;
    if found.state != "ready" {
        return Err(AppError::not_found("takeout.gone"));
    }
    Ok(json!({ "rows": [], "printed": { "takeout": found.id } }))
}

/// A takeout as its screens show it. The size in megabytes, two places.
fn row(one: &Takeout) -> Value {
    json!({
        "id": one.id,
        "day": one.day,
        "askedAt": one.asked_at,
        "state": one.state,
        "madeAt": one.made_at,
        "until": one.until,
        "size": one.bytes.map(megabytes),
        "sizeUnit": "MB",
        "files": one.files,
        "downloads": one.downloads,
        "ready": one.state == "ready",
    })
}

fn megabytes(bytes: i64) -> String {
    const MB: i64 = 1_048_576;
    let hundredths = (bytes % MB) * 100 / MB;
    format!("{}.{hundredths:02}", bytes / MB)
}

/// Make what owners asked for, one at a time, tell each owner, and remove
/// what is past its days: a loop of its own, so a large workspace being
/// written holds up no other workspace's jobs.
///
/// Once the server is stopping, no round starts and no next takeout is
/// claimed; the one being made is finished and told, and the loop ends (#32).
pub fn start(db: Db, store: Store, stopping: Stopping) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut beat = tokio::time::interval(std::time::Duration::from_secs(TICK_SECONDS));
        while next_beat(&mut beat, &stopping).await {
            if let Err(err) = round_while(&db, &store, || !stopping.asked()).await {
                tracing::error!(error = %err, "the owners' takeouts could not be made");
            }
        }
        tracing::info!("the owners' takeouts have stopped");
    })
}

/// A whole round, as the tests run one.
#[cfg(test)]
pub(crate) async fn round(db: &Db, store: &Store) -> Result<()> {
    round_while(db, store, || true).await
}

/// A round that claims a next takeout only while `go_on` says so.
pub(crate) async fn round_while(db: &Db, store: &Store, go_on: impl Fn() -> bool) -> Result<()> {
    takeout::sweep(db, store).await?;
    let platform = db.platform().await?;
    // A takeout finished before a restart, or by a round whose telling
    // failed, is told at this round.
    for made in takeout::untold(&platform).await? {
        if let Err(err) = tell(db, store, &made).await {
            tracing::error!(
                tenant = made.tenant,
                takeout = made.id,
                error = %err,
                "an owner could not be told about their takeout"
            );
        }
    }
    while go_on()
        && let Some(taken) = takeout::claim(&platform, db.clock().now()).await?
    {
        let made = takeout::make(db, store, &taken).await?;
        // A worker whose lease ran out gets the row as it now is; if another
        // worker is still making it, that worker tells the owner.
        if !matches!(made.state.as_str(), "ready" | "failed") {
            continue;
        }
        if let Err(err) = tell(db, store, &made).await {
            tracing::error!(
                tenant = made.tenant,
                takeout = made.id,
                error = %err,
                "an owner could not be told about their takeout"
            );
        }
    }
    Ok(())
}

/// The owner who asked, on the bell, and by mail when it is ready: where to
/// find it and for how long. The mail names no address to open; the file is
/// downloaded only from inside the workspace.
async fn tell(db: &Db, store: &Store, made: &Takeout) -> Result<()> {
    let ctx = Ctx::system(db, store, &made.tenant).await?;
    let ready = made.state == "ready";
    let days = takeout::KEPT_DAYS.to_string();
    notify::raise(
        ctx.handle(),
        Message::to(
            To::Person(made.asked_by.clone()),
            if ready {
                "workspace.takeout_ready"
            } else {
                "workspace.takeout_failed"
            },
        )
        .with(json!({ "day": made.day, "days": days }))
        .pointing_at("screen:workspace.takeouts")
        .once_about("workspace.takeout", made.id.clone()),
    )
    .await?;
    if ready {
        let owner = identity::get_by_id(ctx.handle(), &made.asked_by).await?;
        let params = [("day", made.day.as_str()), ("days", days.as_str())];
        outgoing::queue(
            &ctx,
            Outgoing {
                kind: "takeout".into(),
                about: made.id.clone(),
                address: owner.email,
                subject: in_every_language("takeout.mail.subject", &[])
                    .replace("\n\n---\n\n", SUBJECT_JOIN),
                body: in_every_language("takeout.mail.body", &params),
                files: Vec::new(),
                draft: false,
                for_whom: None,
            },
        )
        .await?;
    }
    // Only now is the owner told: a restart between the file and this mark
    // finds the takeout at the next round and says so again, once.
    takeout::told(&db.platform().await?, &made.id, db.clock().now()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_said_in_megabytes_to_two_places() {
        assert_eq!(megabytes(0), "0.00");
        assert_eq!(megabytes(1_048_576), "1.00");
        assert_eq!(megabytes(9_456_909), "9.01");
    }
}
