//! A workspace at identity schema 110, and one at 112, taking 113, which added
//! four optional fields: the company on an assistant step, the approval request on a retry
//! key, and on an approval request the record its write made and what the card
//! its asker pressed had shown.
//!
//! Each is kept as the file that shipped rather than rebuilt from today's, because the
//! point is a database somebody really has.

use xlarge_platform::agents::memory;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{approval, schema};

const TENANT_SCHEMA_V110: &str = include_str!("fixtures/tenant-schema-v110.surql");
/// What 112 shipped: `fn::named`, and none of the four fields.
const TENANT_SCHEMA_V112: &str = include_str!("fixtures/tenant-schema-v112.surql");

const TABLES: [&str; 5] = [
    "agent_conversation",
    "agent_turn",
    "approval_request",
    "approval_step",
    "retry_key",
];

async fn rows(handle: &Handle) -> Result<Vec<Vec<serde_json::Value>>> {
    let mut all = Vec::new();
    for table in TABLES {
        let mut found = handle
            .conn()
            .query("SELECT * FROM type::table($table) ORDER BY id")
            .bind(("table", table))
            .await
            .map_err(AppError::from)?;
        all.push(found.take(0).map_err(AppError::from)?);
    }
    Ok(all)
}

/// The version a workspace carries, put back so the whole file is applied
/// again, as it is when a boot stopped before it wrote the version down.
async fn back_to(handle: &Handle, version: u32) -> Result<()> {
    handle
        .conn()
        .query(format!(
            "UPDATE type::record('{table}', 'identity') SET version = {version}, fingerprint = NONE",
            table = schema::VERSION_TABLE
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[tokio::test]
async fn a_workspace_at_110_upgrades_twice_and_keeps_its_conversations_and_waiting_approvals()
-> Result<()> {
    upgrades_twice(110, TENANT_SCHEMA_V110).await
}

/// The version before this one had the number these fields were first given, so
/// a workspace already there has to get them too.
#[tokio::test]
async fn a_workspace_at_112_gets_the_four_fields_and_keeps_its_rows() -> Result<()> {
    upgrades_twice(112, TENANT_SCHEMA_V112).await
}

async fn upgrades_twice(from: u32, shipped: &str) -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    assert!(schema::apply(&handle, "identity", from, shipped).await?);
    let mut people = Vec::new();
    for (email, role) in [
        ("asker@example.com", Role::Operator),
        ("decider@example.com", Role::Manager),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        people.push(identity::get_user(&handle, email).await?.id);
    }
    let (asker, decider) = (&people[0], &people[1]);

    // What it wrote: a conversation whose last step waits, a key already
    // spent and a request nobody has decided.
    handle
        .conn()
        .query(
            "CREATE company:the SET name = 'Acme';
             CREATE agent_conversation:old SET person = type::record('app_user', $asker),
                 title = 'Two notes', created_at = d'2026-12-20T09:00:00Z',
                 last_at = d'2026-12-20T09:00:01Z';
             CREATE agent_turn:asked SET conversation = agent_conversation:old, speaker = 'person',
                 words = 'Two notes', at = d'2026-12-20T09:00:00Z';
             CREATE agent_turn:answered SET conversation = agent_conversation:old,
                 speaker = 'model', words = '', at = d'2026-12-20T09:00:01Z',
                 tool_steps = [{ action: 'book.get', outcome: 'done' },
                               { action: 'book.note', outcome: 'waiting' }];
             CREATE retry_key:spent SET action = 'book.note', at = time::now(), done = true,
                 written = 'note:first';
             CREATE approval_request:waiting SET subject = 'stock.adjustment',
                 requested_by = type::record('app_user', $asker), company = company:the,
                 action = 'stock.post_adjustment', input = { move: 'stock_move:one' };
             CREATE approval_step:first SET request = approval_request:waiting, position = 0,
                 needs_role = 'manager';",
        )
        .bind(("asker", asker.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    // The shipped file knows none of the four, so a write of one is refused.
    let too_early = handle
        .conn()
        .query("UPDATE approval_request:waiting SET written = 'note:second'")
        .await
        .and_then(|response| response.check());
    assert!(too_early.is_err(), "{from} has no such field yet");
    let before = rows(&handle).await?;
    assert_eq!(
        before.iter().map(Vec::len).collect::<Vec<_>>(),
        [1, 2, 1, 1, 1]
    );

    for round in ["the first upgrade", "the second upgrade"] {
        assert!(identity::migrate(&handle).await?, "{round}");
        // Definitions are live before the background index build publishes the version.
        crate::index_build::recorded(&handle, "identity", identity::SCHEMA_VERSION).await?;
        assert_eq!(
            schema::current_version(&handle, "identity").await?,
            Some(identity::SCHEMA_VERSION),
            "{round}"
        );
        assert!(
            schema::current_version(&handle, "identity").await? > Some(from),
            "{round} is a step past {from}"
        );
        assert_eq!(rows(&handle).await?, before, "{round} changed a row");
        assert!(!identity::migrate(&handle).await?, "{round} is finished");
        back_to(&handle, from).await?;
    }
    identity::migrate(&handle).await?;

    // Read as the product reads them, not only as rows.
    let opened = memory::opened(&handle, asker, "old").await?;
    assert_eq!(opened.turns.len(), 2);
    let steps = &opened.turns[1].steps;
    assert_eq!(steps[1].outcome, "waiting");
    assert!(steps.iter().all(|step| step.company.is_none()));
    let waiting = approval::inbox(&handle, decider).await?;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].request, "waiting");

    // And 113's four fields are there to be written.
    handle
        .conn()
        .query(
            "CREATE agent_turn SET conversation = agent_conversation:old, speaker = 'model',
                 words = '', tool_steps = [{ action: 'book.note', outcome: 'waiting', company: 'the' }];
             CREATE approval_request:reviewed SET subject = 'stock.adjustment',
                 requested_by = type::record('app_user', $asker), company = company:the,
                 action = 'stock.post_adjustment', input = {}, reviewed = 'what the card showed';
             UPDATE retry_key:spent SET approval = 'waiting';
             UPDATE approval_request:waiting SET written = 'note:second';",
        )
        .bind(("asker", asker.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let now = rows(&handle).await?;
    assert!(
        now[1]
            .iter()
            .any(|turn| turn["tool_steps"][0]["company"] == "the")
    );
    assert_eq!(now[4][0]["approval"], "waiting");
    assert!(
        now[2]
            .iter()
            .any(|request| request["reviewed"] == "what the card showed")
    );

    // The request can still be decided by somebody else.
    let grant = identity::sign_in(&handle, "decider@example.com", "a long enough password").await?;
    let manager = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    approval::decide(&manager, &[], &waiting[0].id, "rejected").await?;
    assert!(approval::inbox(&handle, decider).await?.is_empty());
    Ok(())
}
