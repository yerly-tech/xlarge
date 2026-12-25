//! The files a schedule's runs keep (spec 133): gone after seven days, unless
//! a mail that carries them is still waiting in the outbox.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::outgoing::{self, Outgoing};
use xlarge_platform::report_schedules;
use xlarge_platform::tenant::{self, NewTenant};

async fn ready() -> Result<(Db, Ctx)> {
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
    identity::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.example".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: None,
        },
    )
    .await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok((db, ctx))
}

/// Asked once for each run, and by the run's own id, which spec 138 copies
/// into a parameter first: a run whose mail still waits keeps its files, and
/// its neighbour's do not stay on its account.
#[tokio::test]
async fn a_run_s_files_go_after_seven_days_unless_its_mail_still_waits() -> Result<()> {
    let (_db, ctx) = ready().await?;
    ctx.handle()
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE report_schedule:weekly SET title = 'Weekly', surface = 'samples',
                 screen = 'samples.list', language = 'en', recipients = ['lab@acme.example'],
                 every = 'week', hour = 8, weekday = 1, next_at = time::now(), made_by = $owner;
             CREATE report_run:old SET schedule = report_schedule:weekly,
                 at = time::now() - 8d, state = 'attached', files = ['file-old'];
             CREATE report_run:waiting SET schedule = report_schedule:weekly,
                 at = time::now() - 8d, state = 'attached', files = ['file-waiting'];
             CREATE report_run:new SET schedule = report_schedule:weekly,
                 at = time::now() - 1d, state = 'attached', files = ['file-new'];",
        )
        .await?
        .check()?;
    outgoing::queue(
        &ctx,
        Outgoing {
            kind: "reports.scheduled".into(),
            about: "report_run:waiting".into(),
            address: "lab@acme.example".into(),
            subject: "Weekly".into(),
            body: "Attached.".into(),
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;

    report_schedules::forget(&ctx).await?;

    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT VALUE [record::id(id), files] FROM report_run ORDER BY id")
        .await?;
    let runs: Vec<(String, Vec<String>)> = found.take(0)?;
    assert_eq!(
        runs,
        vec![
            ("new".to_string(), vec!["file-new".to_string()]),
            ("old".to_string(), Vec::new()),
            ("waiting".to_string(), vec!["file-waiting".to_string()]),
        ]
    );
    Ok(())
}
