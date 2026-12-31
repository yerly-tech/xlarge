//! The bell fills by itself, and says the same thing once.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::notify::{self, Level, Message, NewRule, To};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::test_support::deadline;

async fn ready() -> Result<(Db, Ctx)> {
    ready_on(xlarge_platform::clock::Clock::System).await
}

async fn ready_on(clock: xlarge_platform::clock::Clock) -> Result<(Db, Ctx)> {
    let db = Db::in_memory().await?.with_clock(clock);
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
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    // Something for a rule to find.
    handle
        .conn()
        .query(
            "DEFINE TABLE sample SCHEMALESS;
             CREATE sample:one SET code = 'S-1', overdue = true;
             CREATE sample:two SET code = 'S-2', overdue = true;
             CREATE sample:three SET code = 'S-3', overdue = false;",
        )
        .await?
        .check()?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok((db, ctx))
}

fn overdue_rule() -> NewRule {
    NewRule {
        key: "samples.overdue".into(),
        name: "Samples past their date".into(),
        query: "SELECT record::id(id) AS id, code FROM sample WHERE overdue = true".into(),
        code: "samples.overdue".into(),
        level: Some(Level::Warning),
        role: Some(Role::Manager),
        link: Some("screen:partners.list".into()),
    }
}

#[tokio::test]
async fn a_rule_raises_one_notification_for_each_row_it_finds() -> Result<()> {
    let (_db, ctx) = ready().await?;
    notify::put_rule(ctx.handle(), overdue_rule()).await?;

    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.rules, 1);
    assert_eq!(found.raised, 2, "two samples are overdue, the third is not");

    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;
    let waiting = notify::unread(ctx.handle(), &owner.id, Role::Manager).await?;
    assert_eq!(waiting.len(), 2);
    assert_eq!(waiting[0].code, "samples.overdue");
    assert_eq!(waiting[0].level, "warning");
    assert_eq!(waiting[0].link.as_deref(), Some("screen:partners.list"));
    // The row's own fields are the parameters, so the message can name the
    // sample without anybody writing a sentence anywhere.
    let params = waiting[0].params.as_ref().expect("params");
    assert!(
        params["code"]
            .as_str()
            .unwrap_or_default()
            .starts_with("S-")
    );
    Ok(())
}

#[tokio::test]
// invariant 168
async fn running_the_rules_again_does_not_say_the_same_thing_twice() -> Result<()> {
    let (_db, ctx) = ready().await?;
    notify::put_rule(ctx.handle(), overdue_rule()).await?;

    notify::evaluate(&ctx).await?;
    let second = notify::evaluate(&ctx).await?;
    assert_eq!(second.raised, 0);
    assert_eq!(
        second.already_known, 2,
        "a bell that repeats itself is ignored"
    );

    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;
    assert_eq!(
        notify::unread(ctx.handle(), &owner.id, Role::Manager)
            .await?
            .len(),
        2
    );

    // A new row is new news.
    ctx.handle()
        .conn()
        .query("CREATE sample:four SET code = 'S-4', overdue = true")
        .await?
        .check()?;
    let third = notify::evaluate(&ctx).await?;
    assert_eq!(third.raised, 1);
    Ok(())
}

#[tokio::test]
async fn a_rule_that_is_switched_off_says_nothing() -> Result<()> {
    let (_db, ctx) = ready().await?;
    notify::put_rule(ctx.handle(), overdue_rule()).await?;
    notify::set_rule_enabled(ctx.handle(), "samples.overdue", false).await?;

    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.rules, 0);
    assert_eq!(found.raised, 0);
    Ok(())
}

#[tokio::test]
async fn a_broken_rule_stops_itself_and_not_the_others() -> Result<()> {
    let (_db, ctx) = ready().await?;
    notify::put_rule(ctx.handle(), overdue_rule()).await?;
    notify::put_rule(
        ctx.handle(),
        NewRule {
            key: "nonsense".into(),
            name: "Points at a table nobody made".into(),
            query: "SELECT id FROM table_that_is_not_there".into(),
            code: "nonsense".into(),
            ..overdue_rule()
        },
    )
    .await?;

    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.broken, 1);
    assert_eq!(found.raised, 2, "the working rule still worked");
    Ok(())
}

#[tokio::test]
async fn a_rule_that_is_not_a_read_is_refused_by_the_product_and_by_the_database() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let err = notify::put_rule(
        ctx.handle(),
        NewRule {
            key: "mischief".into(),
            name: "Not a read at all".into(),
            query: "DELETE sample".into(),
            code: "mischief".into(),
            ..overdue_rule()
        },
    )
    .await
    .expect_err("a rule is a question, not an instruction");
    assert_eq!(err.code, "notify.rule_not_a_single_read");
    assert_eq!(err.field.as_deref(), Some("query"));

    // And the schema refuses the same thing for anybody who reaches past the
    // product, which is why a rule is checked in two places.
    for query in ["DELETE sample", "SELECT * FROM sample; USE DB t_other"] {
        let written = ctx
            .handle()
            .conn()
            .query("CREATE alert_rule SET key = 'direct', name = 'x', query = $query, code = 'x'")
            .bind(("query", query))
            .await?
            .check();
        assert!(written.is_err(), "the schema let `{query}` through");
    }
    Ok(())
}

#[tokio::test]
// invariant 165
async fn one_person_is_told_and_another_is_not() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;
    identity::create_user(
        ctx.handle(),
        NewUser {
            email: "other@example.com".into(),
            name: "Other".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let other = identity::get_user(ctx.handle(), "other@example.com").await?;

    notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.assigned")
            .at(Level::Info)
            .with(serde_json::json!({ "name": "Globex" })),
    )
    .await?;

    assert_eq!(
        notify::unread(ctx.handle(), &owner.id, Role::Owner)
            .await?
            .len(),
        1
    );
    assert!(
        notify::unread(ctx.handle(), &other.id, Role::Staff)
            .await?
            .is_empty(),
        "a message for one person is not a message for everybody"
    );
    Ok(())
}

#[tokio::test]
// invariant 164 167
async fn reading_one_takes_it_off_the_bell() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;
    let raised = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.assigned"),
    )
    .await?
    .expect("raised");

    // Somebody else cannot mark it read for them, whatever id they send.
    identity::create_user(
        ctx.handle(),
        NewUser {
            email: "nosy@example.com".into(),
            name: "Nosy".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let nosy = identity::get_user(ctx.handle(), "nosy@example.com").await?;
    let err = notify::mark_read(ctx.handle(), &raised.id, &nosy.id, Role::Staff)
        .await
        .expect_err("not theirs to read");
    assert_eq!(err.code, "notify.not_found");
    assert_eq!(
        notify::unread(ctx.handle(), &owner.id, Role::Owner)
            .await?
            .len(),
        1
    );

    notify::mark_read(ctx.handle(), &raised.id, &owner.id, Role::Owner).await?;
    assert!(
        notify::unread(ctx.handle(), &owner.id, Role::Owner)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn the_bell_fills_without_being_asked() -> Result<()> {
    use futures::StreamExt;

    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;

    // A live query: the database tells us, rather than being asked every
    // minute. The previous system polled every sixty seconds and called it
    // freshness.
    let mut stream = Box::pin(notify::watch(ctx.handle().clone(), &owner.id, Role::Owner).await?);

    notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.assigned")
            .with(serde_json::json!({ "name": "Globex" })),
    )
    .await?;

    let arrived = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, stream.next())
        .await
        .expect("a notification arrives without anybody asking for it")
        .expect("the stream is open");
    assert_eq!(arrived["code"], "partners.assigned");
    assert_eq!(arrived["user"], owner.id);
    Ok(())
}

#[tokio::test]
async fn two_people_watching_at_once_are_both_told() -> Result<()> {
    use futures::StreamExt;

    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;

    // Two streams on the same connection: a browser tab each, or two people.
    let mut first = Box::pin(notify::watch(ctx.handle().clone(), &owner.id, Role::Owner).await?);
    let mut second = Box::pin(notify::watch(ctx.handle().clone(), &owner.id, Role::Owner).await?);

    notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.assigned"),
    )
    .await?;

    let a = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, first.next()).await;
    let b = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, second.next()).await;
    assert!(a.is_ok(), "the first watcher was told");
    assert!(b.is_ok(), "and so was the second");
    Ok(())
}

/// Everybody listening on one server shares one live query on the bell, each
/// is told only what is theirs, and the last to leave ends it (spec 032's
/// lesson, `just rehearse bell`).
#[tokio::test]
async fn everybody_listening_shares_one_query_and_the_last_ends_it() -> Result<()> {
    use futures::StreamExt;

    let (_db, ctx) = ready().await?;
    let handle = ctx.handle().clone();
    let owner = identity::get_user(&handle, "owner@example.com").await?;
    let staff = identity::create_user(
        &handle,
        NewUser {
            email: "staff@example.com".into(),
            name: "Staff".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let lives = |handle: xlarge_platform::db::Handle| async move {
        let mut info = handle
            .conn()
            .query("INFO FOR TABLE notification")
            .await
            .map_err(xlarge_platform::error::AppError::from)?;
        let info: Option<serde_json::Value> = info
            .take(0)
            .map_err(xlarge_platform::error::AppError::from)?;
        Ok::<usize, xlarge_platform::error::AppError>(
            info.and_then(|info| info["lives"].as_object().map(serde_json::Map::len))
                .unwrap_or(0),
        )
    };

    let mut owners = Vec::new();
    for _ in 0..3 {
        owners.push(Box::pin(
            notify::watch(handle.clone(), &owner.id, Role::Owner).await?,
        ));
    }
    let mut theirs = Box::pin(notify::watch(handle.clone(), &staff.id, Role::Staff).await?);
    assert_eq!(lives(handle.clone()).await?, 1, "one query for all four");

    notify::raise(
        &handle,
        Message::to(To::Person(owner.id.clone()), "partners.assigned"),
    )
    .await?;
    for listening in &mut owners {
        let told = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, listening.next()).await;
        assert!(
            matches!(told, Ok(Some(_))),
            "every tab of the owner's is told"
        );
    }
    let not_theirs = tokio::time::timeout(deadline(300), theirs.next()).await;
    assert!(
        not_theirs.is_err(),
        "the staff member is told nothing of it"
    );

    drop(owners);
    drop(theirs);
    let until = tokio::time::Instant::now() + xlarge_platform::db::TEST_BUDGET;
    // bounded: every turn checks `until`, and past it the loop breaks.
    loop {
        let left = lives(handle.clone()).await?;
        if left == 0 || tokio::time::Instant::now() > until {
            assert_eq!(left, 0, "the last to leave ends the query");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Ok(())
}

#[tokio::test]
async fn a_watcher_is_told_about_a_write_that_came_from_somewhere_else() -> Result<()> {
    use futures::StreamExt;

    let (db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;

    // The watcher holds one handle on the tenant; the write arrives on another,
    // which is what happens in a server: one request opened the stream and a
    // different request made the change.
    let mut watching = Box::pin(notify::watch(ctx.handle().clone(), &owner.id, Role::Owner).await?);
    let elsewhere = db.tenant(&TenantId::parse("acme")?).await?;
    notify::raise(
        &elsewhere,
        Message::to(To::Person(owner.id.clone()), "partners.assigned"),
    )
    .await?;

    let arrived = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, watching.next()).await;
    assert!(
        arrived.is_ok(),
        "a bell that only rings for the person who rang it is not a bell"
    );
    Ok(())
}

#[tokio::test]
async fn a_stream_outlives_the_request_that_opened_it() -> Result<()> {
    use futures::StreamExt;

    let (db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;

    // Exactly what a web request does: open the stream, then go away. Every
    // clone of a database handle is its own session and a session's live
    // queries die with it, so a stream that borrowed its handle would go quiet
    // the moment the request returned. This is that, caught.
    let mut watching = {
        let request = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        Box::pin(notify::watch(request.handle().clone(), &owner.id, Role::Owner).await?)
    };

    let elsewhere = db.tenant(&TenantId::parse("acme")?).await?;
    notify::raise(
        &elsewhere,
        Message::to(To::Person(owner.id.clone()), "partners.assigned"),
    )
    .await?;

    let arrived = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, watching.next())
        .await
        .expect("the stream is still listening")
        .expect("and it said something");
    assert_eq!(arrived["code"], "partners.assigned");
    Ok(())
}

#[tokio::test]
async fn a_rule_that_is_more_than_one_question_is_refused_when_it_is_written() -> Result<()> {
    let (_db, ctx) = ready().await?;

    // The shape the audit used to read another workspace's people: a SELECT, a
    // semicolon, and a USE.
    let err = notify::put_rule(
        ctx.handle(),
        NewRule {
            key: "escape".into(),
            query: "SELECT * FROM alert_rule LIMIT 0; USE DB t_victim; SELECT * FROM app_user"
                .into(),
            ..overdue_rule()
        },
    )
    .await
    .expect_err("a batch is not a rule");
    assert_eq!(err.code, "notify.rule_not_a_single_read");

    // And a single SELECT that deletes from inside itself.
    let err = notify::put_rule(
        ctx.handle(),
        NewRule {
            key: "vandal".into(),
            query: "SELECT (DELETE sample) FROM sample".into(),
            ..overdue_rule()
        },
    )
    .await
    .expect_err("a rule changes nothing");
    assert_eq!(err.code, "notify.rule_not_a_single_read");
    assert!(notify::rules(ctx.handle()).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_rule_that_names_a_credential_table_in_a_string_never_runs() -> Result<()> {
    let (_db, ctx) = ready().await?;
    // The shapes the phase-2 injection audit measured past this wall: the
    // table's name is a string (data to the scan), or `::` has spaces round it
    // (a different substring). Writing one is refused ...
    let hostile = [
        "SELECT 'the-managers-user-id' AS to, code_hash FROM 'login_code'",
        "SELECT id, email FROM \"app_user\"",
        "SELECT id FROM type :: table('app_user')",
    ];
    for query in hostile {
        let err = notify::put_rule(
            ctx.handle(),
            NewRule {
                key: "peek".into(),
                name: "How people sign in".into(),
                query: query.into(),
                ..overdue_rule()
            },
        )
        .await
        .expect_err(query);
        assert_eq!(err.code, "notify.rule_reads_a_secret", "{query}");
    }

    // ... and a row written straight into the table, past the product, is
    // counted broken at run time and never sent to the driver.
    for (index, query) in hostile.into_iter().enumerate() {
        ctx.handle()
            .conn()
            .query(
                "CREATE type::record('alert_rule', $key) SET key = $key, name = 'x',
                     query = $query, code = 'x', level = 'info', enabled = true",
            )
            .bind(("key", format!("peek_{index}")))
            .bind(("query", query))
            .await?
            .check()?;
    }
    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.rules, 3);
    assert_eq!(found.broken, 3, "a rule that peeks is not run");
    assert_eq!(found.raised, 0, "and nobody is told what it saw");
    Ok(())
}

#[tokio::test]
async fn a_hostile_rule_already_in_the_table_is_never_run() -> Result<()> {
    let (_db, ctx) = ready().await?;

    // Written straight into the database, past the product: the schema lets a
    // semicolon-free SELECT through, and only the check at run time stops it.
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('alert_rule', 'vandal') SET key = 'vandal', name = 'x',
                 query = 'SELECT (DELETE sample) FROM sample', code = 'x', level = 'info',
                 enabled = true",
        )
        .await?
        .check()?;

    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.broken, 1, "counted, and not run");

    let mut response = ctx.handle().conn().query("SELECT id FROM sample").await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows.len(), 3, "the samples are all still there");
    Ok(())
}

#[tokio::test]
async fn a_rule_whose_rows_name_no_record_still_says_a_thing_once() -> Result<()> {
    // The index that raises an alert once does not hold when `about` is empty,
    // and a rule that counts rather than lists has no id to put there. It rang
    // the bell every five minutes with the same count, until the bell held
    // nothing else.
    let (_db, ctx) = ready().await?;
    notify::put_rule(
        ctx.handle(),
        NewRule {
            key: "samples.overdue_count".into(),
            name: "How many samples are late".into(),
            query: "SELECT count() AS overdue FROM sample WHERE overdue = true GROUP ALL".into(),
            ..overdue_rule()
        },
    )
    .await?;

    assert_eq!(notify::evaluate(&ctx).await?.raised, 1);
    let again = notify::evaluate(&ctx).await?;
    assert_eq!(
        (again.raised, again.already_known),
        (0, 1),
        "the same count, said once"
    );

    // A different count is a different thing to say.
    ctx.handle()
        .conn()
        .query("UPDATE sample:three SET overdue = true")
        .await?
        .check()?;
    assert_eq!(notify::evaluate(&ctx).await?.raised, 1);
    Ok(())
}

#[tokio::test]
async fn a_listener_who_leaves_takes_their_query_with_them() -> Result<()> {
    // The database answers a live query for as long as it exists. Dropping the
    // stream used to leave it there: the driver's clean-up ran in a session
    // that did not own it, and every bell ever closed went on being evaluated
    // on every notification, for ever.
    let (_db, ctx) = ready().await?;
    let lives = |handle: xlarge_platform::db::Handle| async move {
        let mut response = handle.conn().query("INFO FOR TABLE notification").await?;
        let info: Option<serde_json::Value> = response.take(0)?;
        Result::Ok(
            info.and_then(|info| info["lives"].as_object().map(|lives| lives.len()))
                .unwrap_or(0),
        )
    };

    let stream = notify::watch(ctx.handle().clone(), "owner", Role::Owner).await?;
    assert_eq!(
        lives(ctx.handle().clone()).await?,
        1,
        "somebody is listening"
    );
    drop(stream);

    let mut left = 1;
    for _ in 0..40 {
        left = lives(ctx.handle().clone()).await?;
        if left == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(left, 0, "nobody is, and the database knows it");
    Ok(())
}

/// A second workspace on the same server, set up exactly like the first: its
/// own database, its own owner, and a sample carrying the same record id as
/// the first one's. The same id on purpose — the index that raises an alert
/// once is (rule, about), so if the two workspaces shared a table the second
/// one's bell would be swallowed as something already said.
async fn another_workspace(db: &Db, key: &str, code: &str) -> Result<Ctx> {
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: "Globex".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: format!("owner@{key}.example"),
            name: "Their Owner".into(),
            role: Role::Owner,
            password: None,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE sample SCHEMALESS;
             CREATE sample:one SET code = $code, overdue = true;",
        )
        .bind(("code", code.to_string()))
        .await?
        .check()?;
    Ctx::system(db, &Store::in_memory(), key).await
}

#[tokio::test]
// invariant 173 175
async fn an_alert_raised_in_one_workspace_is_never_seen_in_another() -> Result<()> {
    let (db, acme) = ready().await?;
    let globex = another_workspace(&db, "globex", "G-1").await?;
    // The same rule, by the same key, in both. Nothing here is isolated by one
    // workspace simply never having asked the question.
    notify::put_rule(acme.handle(), overdue_rule()).await?;
    notify::put_rule(globex.handle(), overdue_rule()).await?;

    // One workspace's engine runs. The other's has not.
    assert_eq!(notify::evaluate(&acme).await?.raised, 2);

    let theirs = identity::get_user(globex.handle(), "owner@globex.example").await?;
    assert!(
        notify::unread(globex.handle(), &theirs.id, Role::Owner)
            .await?
            .is_empty(),
        "our samples rang their bell"
    );
    let mut response = globex
        .handle()
        .conn()
        .query("SELECT code FROM notification")
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert!(
        rows.is_empty(),
        "and it is not even in their database: {rows:?}"
    );

    // Now their engine runs. Their sample and ours carry the same record id
    // under the same rule key, so a shared table would count this one as
    // already known and say nothing.
    let found = notify::evaluate(&globex).await?;
    assert_eq!(
        (found.raised, found.already_known),
        (1, 0),
        "their overdue sample is news to them, whatever ours is called"
    );

    let waiting = notify::unread(globex.handle(), &theirs.id, Role::Owner).await?;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].params.as_ref().expect("params")["code"], "G-1");

    // And ours are still only ours, counted and named.
    let owner = identity::get_user(acme.handle(), "owner@example.com").await?;
    let mine = notify::unread(acme.handle(), &owner.id, Role::Owner).await?;
    assert_eq!(
        mine.len(),
        2,
        "no third notification arrived from next door"
    );
    for notice in &mine {
        let code = notice.params.as_ref().expect("params")["code"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(code.starts_with("S-"), "{code} is a document of theirs");
    }
    Ok(())
}

#[tokio::test]
// invariant 178
async fn a_new_notification_is_unread_and_says_info_until_somebody_says_otherwise() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;

    // Nobody said how loud it was, and nobody said it had been read.
    let quiet = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.assigned"),
    )
    .await?
    .expect("raised");
    assert_eq!(quiet.level, "info");
    assert!(
        quiet.read_at.is_none(),
        "a notification nobody has seen yet is unread"
    );

    // Past the product, with no level written at all: the database fills it
    // in. This is where the previous system kept the rule, as a column
    // default, and it is still where somebody reaching past an action lands.
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('notification', 'bare') SET
                 user = $user, code = 'partners.assigned'",
        )
        .bind(("user", owner.id.clone()))
        .await?
        .check()?;

    // `unread` is the `read_at IS NONE` predicate itself, so both rows being
    // here is the second half of the promise.
    let waiting = notify::unread(ctx.handle(), &owner.id, Role::Owner).await?;
    assert_eq!(waiting.len(), 2, "the bare row is unread too");
    assert!(
        waiting.iter().all(|notice| notice.level == "info"),
        "{waiting:?}"
    );

    // And a level nobody defined is not a quieter way of saying something.
    let shouted = ctx
        .handle()
        .conn()
        .query(
            "CREATE type::record('notification', 'loud') SET
                 user = $user, code = 'partners.assigned', level = 'critical'",
        )
        .bind(("user", owner.id.clone()))
        .await
        .and_then(|response| response.check());
    assert!(shouted.is_err(), "'critical' is not a level");

    // Unless somebody says otherwise. A caller who names a level gets it, and
    // reading one writes the timestamp the default left empty — neither is
    // pinned by the default being there.
    let loud = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.duplicate_code").at(Level::Danger),
    )
    .await?
    .expect("raised");
    assert_eq!(loud.level, "danger");

    notify::mark_read(ctx.handle(), &quiet.id, &owner.id, Role::Owner).await?;
    let waiting = notify::unread(ctx.handle(), &owner.id, Role::Owner).await?;
    assert!(
        !waiting.iter().any(|notice| notice.id == quiet.id),
        "unread is a fact about a timestamp, not a default nothing can change"
    );
    Ok(())
}

/// A rule asks "past its day" against the workspace's day, handed to it as
/// `$today`, not against the database's clock — so a rehearsal's clock and the
/// workspace's timezone both reach it. 21:30 UTC on the 16th is the 17th in
/// Istanbul: a sample due on the 16th is overdue there, one due on the 17th is
/// not yet.
#[tokio::test]
async fn an_alert_rule_asks_about_the_workspace_s_day() -> Result<()> {
    let (_db, ctx) =
        ready_on(xlarge_platform::clock::Clock::fixed("2026-09-16T21:30:00Z").expect("an instant"))
            .await?;
    ctx.handle()
        .conn()
        .query(
            "CREATE sample:due_yesterday SET code = 'D-16', due_on = '2026-09-16';
             CREATE sample:due_today SET code = 'D-17', due_on = '2026-09-17';",
        )
        .await?
        .check()?;
    notify::put_rule(
        ctx.handle(),
        NewRule {
            key: "past_due".into(),
            name: "Past its day".into(),
            query: "SELECT record::id(id) AS id, code FROM sample WHERE due_on != NONE AND due_on < $today"
                .into(),
            code: "sample.past_due".into(),
            ..overdue_rule()
        },
    )
    .await?;
    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.broken, 0);
    let told: Vec<String> = ctx
        .handle()
        .conn()
        .query("SELECT VALUE about FROM notification WHERE rule = 'past_due'")
        .await?
        .take(0)?;
    assert_eq!(told, vec!["due_yesterday".to_string()]);
    Ok(())
}

/// A rule a module shipped stops with that module's grant, and a workspace's
/// own rule does not.
///
/// A module's hooks stop when its grant goes (`Registry::may_run`), its
/// subscribers stop (`event::drain`) and its jobs are refused
/// (`a_job_naming_a_module_the_tenant_may_not_use_is_refused_like_anything_else`).
/// Its alert rules did not: `evaluate` ran every enabled row of `alert_rule`
/// with no entitlement filter at all, so a trial that lapsed on its own went on
/// querying that module's tables every five minutes and ringing a fresh bell at
/// every manager — each one pointing at a screen the door then refuses, for
/// ever, unless an owner found and switched off each rule by hand.
///
/// The key's first word is the module, and only where this build has a module
/// of that name: a workspace writes its own rules and may call one anything.
#[tokio::test]
async fn a_rule_a_module_shipped_stops_with_that_modules_grant() -> Result<()> {
    let (db, ctx) = ready().await?;
    // A module's seed sows a rule keyed with the module's own name, the way
    // `stock.lot_expired` and `calibration.overdue` are.
    notify::put_rule(ctx.handle(), overdue_rule()).await?;
    // And this build has a module called `samples`: its schema was applied to
    // this database at boot, entitled or not, which is what every module's is.
    xlarge_platform::schema::apply(
        ctx.handle(),
        "samples",
        1,
        "DEFINE TABLE OVERWRITE sample_note SCHEMALESS;",
    )
    .await?;
    // Two rules of the workspace's own, one of them with a dot in its key that
    // names no module at all. Neither may be caught by this.
    for (key, code) in [
        ("past_due", "sample.past_due"),
        ("daily.late", "sample.late"),
    ] {
        notify::put_rule(
            ctx.handle(),
            NewRule {
                key: key.into(),
                code: code.into(),
                ..overdue_rule()
            },
        )
        .await?;
    }

    // Nobody granted `samples`, and no row means denied.
    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.skipped, 1, "the module's rule ran: {found:?}");
    assert_eq!(found.rules, 2, "the workspace's own two rules: {found:?}");
    assert_eq!(found.raised, 4, "two samples, two rules of their own");
    let told: Vec<String> = ctx
        .handle()
        .conn()
        .query("SELECT VALUE rule FROM notification WHERE rule = 'samples.overdue'")
        .await?
        .take(0)?;
    assert!(
        told.is_empty(),
        "a module nobody has rang the bell: {told:?}"
    );

    // Granted, and it runs. A context reads what the workspace may use once, at
    // the door, so each leg opens its own.
    xlarge_platform::entitlement::grant(&db, "acme", "samples", Some("bought it".into()), None)
        .await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let found = notify::evaluate(&ctx).await?;
    assert_eq!((found.skipped, found.rules), (0, 3), "{found:?}");
    assert_eq!(found.raised, 2, "the module's two overdue samples");

    // Taken away, and it stops. Nothing new is raised, and what it said before
    // is left alone: a bell is a record of what was true when it rang.
    xlarge_platform::entitlement::revoke(&db, "acme", "samples").await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    ctx.handle()
        .conn()
        .query("CREATE sample:five SET code = 'S-5', overdue = true")
        .await?
        .check()?;
    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.skipped, 1, "{found:?}");
    assert_eq!(
        found.raised, 2,
        "the new sample is news to the workspace's own two rules and to nobody else"
    );
    let rang: Vec<String> = ctx
        .handle()
        .conn()
        .query("SELECT VALUE about FROM notification WHERE rule = 'samples.overdue'")
        .await?
        .take(0)?;
    assert_eq!(
        rang.len(),
        2,
        "a revoked module's rule rang again: {rang:?}"
    );

    // And a trial that runs out on its own is the same answer, with no operator
    // anywhere near it.
    xlarge_platform::entitlement::grant(
        &db,
        "acme",
        "samples",
        Some("a trial".into()),
        Some(chrono::Utc::now() - chrono::Duration::days(1)),
    )
    .await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let found = notify::evaluate(&ctx).await?;
    assert_eq!(found.skipped, 1, "a grant that has run out is still a no");
    Ok(())
}

/// Everything this person has been told, newest first, read or not.
async fn everything(ctx: &Ctx, user: &str, role: Role) -> Result<Vec<notify::Notification>> {
    let page = xlarge_platform::page::Page {
        limit: Some(50),
        ..Default::default()
    };
    Ok(notify::all_page(ctx.handle(), user, role, &page)
        .await?
        .rows)
}

#[tokio::test]
// invariant 170
async fn marking_everything_read_says_how_many_and_twice_changes_nothing() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;
    for code in ["partners.assigned", "stock.low", "lab_samples.overdue"] {
        notify::raise(
            ctx.handle(),
            Message::to(To::Person(owner.id.clone()), code),
        )
        .await?
        .expect("raised");
    }
    // One read before, which keeps the moment it was read.
    let earlier = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "partners.merged"),
    )
    .await?
    .expect("raised");
    notify::mark_read(ctx.handle(), &earlier.id, &owner.id, Role::Owner).await?;
    // And one for somebody else, which is theirs to read.
    identity::create_user(
        ctx.handle(),
        NewUser {
            email: "other@example.com".into(),
            name: "Other".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let other = identity::get_user(ctx.handle(), "other@example.com").await?;
    notify::raise(
        ctx.handle(),
        Message::to(To::Person(other.id.clone()), "partners.assigned"),
    )
    .await?
    .expect("raised");

    let before = everything(&ctx, &owner.id, Role::Owner).await?;
    assert_eq!(before.len(), 4, "the page is everything, read or not");
    let read_before = before
        .iter()
        .find(|notice| notice.id == earlier.id)
        .and_then(|notice| notice.read_at)
        .expect("read already");

    assert_eq!(
        notify::mark_all_read(ctx.handle(), &owner.id, Role::Owner).await?,
        3,
        "the three unread, not the one read before"
    );
    assert!(
        notify::unread(ctx.handle(), &owner.id, Role::Owner)
            .await?
            .is_empty()
    );
    let once = everything(&ctx, &owner.id, Role::Owner).await?;
    assert_eq!(
        once.iter()
            .find(|notice| notice.id == earlier.id)
            .and_then(|notice| notice.read_at),
        Some(read_before),
        "a notice read before keeps the moment it was read"
    );

    assert_eq!(
        notify::mark_all_read(ctx.handle(), &owner.id, Role::Owner).await?,
        0,
        "nothing is left to mark"
    );
    let twice = everything(&ctx, &owner.id, Role::Owner).await?;
    let moments = |notices: &[notify::Notification]| -> Vec<(String, Option<_>)> {
        notices
            .iter()
            .map(|notice| (notice.id.clone(), notice.read_at))
            .collect()
    };
    assert_eq!(
        moments(&once),
        moments(&twice),
        "pressed again, nothing changed"
    );
    assert_eq!(
        notify::unread(ctx.handle(), &other.id, Role::Staff)
            .await?
            .len(),
        1,
        "somebody else's stays unread"
    );
    Ok(())
}

/// Opening a notice marks it read once and says where it points; somebody
/// else's is not found.
#[tokio::test]
async fn opening_a_notice_reads_it_and_says_where_it_points() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com").await?;
    let raised = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.id.clone()), "stock.low").pointing_at("screen:stock.list"),
    )
    .await?
    .expect("raised");
    let opened = notify::open(ctx.handle(), &raised.id, &owner.id, Role::Owner).await?;
    assert_eq!(opened.link.as_deref(), Some("screen:stock.list"));
    let first = opened.read_at.expect("read");
    let again = notify::open(ctx.handle(), &raised.id, &owner.id, Role::Owner).await?;
    assert_eq!(again.read_at, Some(first), "opened twice, read once");

    identity::create_user(
        ctx.handle(),
        NewUser {
            email: "nosy@example.com".into(),
            name: "Nosy".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let nosy = identity::get_user(ctx.handle(), "nosy@example.com").await?;
    let err = notify::open(ctx.handle(), &raised.id, &nosy.id, Role::Staff)
        .await
        .expect_err("not theirs");
    assert_eq!(err.code, "notify.not_found");
    Ok(())
}

/// A busy bell on a real SurrealDB, over two servers (spec 032's lesson): many
/// people listening on one server — one of them a tab that reads nothing —
/// while notifications are raised through both. Every raise is answered, every
/// listener who reads is told of every one, and the server holds one live
/// query for all of them. A query per listener made every notification as many
/// messages on the connection all of the workspace's requests share, and a
/// burst of them was more than SurrealDB would queue: it closed the connection
/// and other people's writes failed with "Connection reset".
///
/// A rehearsal, not a test: `just rehearse bell` starts the database and names
/// it in `XLARGE_REHEARSAL_DB`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a rehearsal: just rehearse bell"]
async fn a_busy_bell_on_a_real_database() -> Result<()> {
    use futures::StreamExt;
    const LISTENERS: usize = 30;
    const WRITERS: usize = 20;
    const EACH: usize = 10;
    let endpoint = std::env::var("XLARGE_REHEARSAL_DB").expect("XLARGE_REHEARSAL_DB");
    let credentials = || {
        Some(xlarge_platform::db::Credentials {
            username: std::env::var("XLARGE_DB_USER").expect("XLARGE_DB_USER"),
            password: std::env::var("XLARGE_DB_PASS").expect("XLARGE_DB_PASS"),
            level: xlarge_platform::db::Level::Root,
        })
    };
    let one = Db::connect_as(&endpoint, "rehearsal", credentials()).await?;
    let two = Db::connect_as(&endpoint, "rehearsal", credentials()).await?;
    tenant::create(
        &one,
        NewTenant {
            key: "bell".into(),
            name: "Bell".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let tenant = TenantId::parse("bell")?;
    let here = one.tenant(&tenant).await?;
    let there = two.tenant(&tenant).await?;
    identity::migrate(&here).await?;
    let owner = identity::create_user(
        &here,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;

    let mut listeners = Vec::new();
    for _ in 0..LISTENERS {
        listeners.push(Box::pin(
            notify::watch(here.clone(), &owner.id, Role::Owner).await?,
        ));
    }
    let lives = {
        let mut info = here
            .conn()
            .query("INFO FOR TABLE notification")
            .await
            .map_err(xlarge_platform::error::AppError::from)?;
        let info: Option<serde_json::Value> = info
            .take(0)
            .map_err(xlarge_platform::error::AppError::from)?;
        info.and_then(|info| info["lives"].as_object().map(serde_json::Map::len))
            .unwrap_or(0)
    };
    assert_eq!(
        lives, 1,
        "one live query for everybody listening on this server"
    );

    let mut slow_tab = listeners.pop().expect("a listener");
    let told: Vec<std::sync::Arc<std::sync::atomic::AtomicUsize>> = (0..listeners.len())
        .map(|_| std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)))
        .collect();
    for (mut listener, count) in listeners.into_iter().zip(told.iter().cloned()) {
        tokio::spawn(async move {
            while listener.next().await.is_some() {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }

    let started = std::time::Instant::now();
    let mut raising = Vec::new();
    for writer in 0..WRITERS {
        let handle = if writer % 2 == 0 {
            here.clone()
        } else {
            there.clone()
        };
        raising.push(tokio::spawn(async move {
            let mut refused = Vec::new();
            for n in 0..EACH {
                let mut message = Message::to(To::Role(Role::Owner), "partners.assigned");
                message.params = Some(serde_json::json!({ "writer": writer, "n": n }));
                if let Err(err) = notify::raise(&handle, message).await {
                    refused.push(format!("{}: {:?}", err.code, err.params));
                }
            }
            refused
        }));
    }
    let mut refused = Vec::new();
    for one in raising {
        refused.extend(one.await.expect("a writer"));
    }
    let raised = started.elapsed();
    assert!(
        refused.is_empty(),
        "{} raises refused: {refused:?}",
        refused.len()
    );

    let total = WRITERS * EACH;
    let until = tokio::time::Instant::now() + xlarge_platform::db::TEST_BUDGET;
    // bounded: every turn checks `until`, and past it the loop breaks.
    loop {
        let behind = told
            .iter()
            .filter(|count| count.load(std::sync::atomic::Ordering::Relaxed) < total)
            .count();
        if behind == 0 || tokio::time::Instant::now() > until {
            assert_eq!(behind, 0, "{behind} listeners were not told of every one");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let all_told = started.elapsed();
    let late = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, slow_tab.next()).await;
    assert!(
        matches!(late, Ok(Some(_))),
        "the tab that read nothing is told when it reads"
    );
    println!(
        "{total} notifications raised over two servers in {raised:?}; all {} listeners reading as they went told of every one {all_told:?} after the first; the one that read nothing told when it read",
        told.len()
    );
    Ok(())
}

async fn a_person(ctx: &Ctx, email: &str, name: &str, role: Role) -> Result<String> {
    identity::create_user(
        ctx.handle(),
        NewUser {
            email: email.into(),
            name: name.into(),
            role,
            password: None,
        },
    )
    .await?;
    Ok(identity::get_user(ctx.handle(), email).await?.id)
}

#[tokio::test]
async fn messages_list_what_other_people_sent_this_person_alone() -> Result<()> {
    // Spec 075: a notice a person's act raised carries its sender, and the
    // Messages list is those of this person's own, newest first, with the
    // sender's name; never a role's, never a rule's, never another person's.
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com")
        .await?
        .id;
    let aylin = a_person(&ctx, "aylin@example.com", "Aylin Demir", Role::Manager).await?;
    let analyst = a_person(&ctx, "analyst@example.com", "Analyst", Role::Staff).await?;
    let other = a_person(&ctx, "other@example.com", "Other", Role::Staff).await?;

    let first = notify::raise(
        ctx.handle(),
        Message::to(To::Person(analyst.clone()), "lab_results.alert.test_given")
            .with(serde_json::json!({ "sample": "S-1", "parameter": "pH", "from": "Aylin Demir" }))
            .pointing_at("screen:lab_results.mine")
            .once_about("lab_results.test_given", "t1@a@1")
            .sent_by(aylin.clone()),
    )
    .await?
    .expect("raised");
    assert_eq!(first.sender.as_deref(), Some(aylin.as_str()));
    let second = notify::raise(
        ctx.handle(),
        Message::to(To::Person(analyst.clone()), "notify.broadcast").sent_by(owner.clone()),
    )
    .await?
    .expect("raised");
    // What is not a message: the clock's own word to the same person, a word
    // to a role they hold, and a message to somebody else.
    notify::raise(
        ctx.handle(),
        Message::to(To::Person(analyst.clone()), "samples.overdue"),
    )
    .await?;
    notify::raise(
        ctx.handle(),
        Message::to(To::Role(Role::Staff), "notify.broadcast").sent_by(owner.clone()),
    )
    .await?;
    notify::raise(
        ctx.handle(),
        Message::to(To::Person(other.clone()), "notify.broadcast").sent_by(owner.clone()),
    )
    .await?;

    let page = xlarge_platform::page::Page {
        cursor: None,
        limit: Some(1),
        query: None,
    };
    let one = notify::messages_page(ctx.handle(), &analyst, &page).await?;
    assert_eq!(one.rows.len(), 1);
    assert_eq!(one.rows[0].id, second.id, "newest first");
    assert_eq!(one.rows[0].sender.name.as_deref(), Some("Owner"));
    let rest = notify::messages_page(
        ctx.handle(),
        &analyst,
        &xlarge_platform::page::Page {
            cursor: one.next_cursor.clone(),
            limit: Some(10),
            query: None,
        },
    )
    .await?;
    assert_eq!(rest.rows.len(), 1, "two messages in all: {rest:?}");
    assert_eq!(rest.rows[0].id, first.id);
    assert_eq!(rest.rows[0].sender.name.as_deref(), Some("Aylin Demir"));
    assert_eq!(
        rest.rows[0].link.as_deref(),
        Some("screen:lab_results.mine")
    );
    assert!(rest.next_cursor.is_none());

    // One row in two places: opened from Messages, read on the bell, and the
    // other way round.
    notify::open(ctx.handle(), &first.id, &analyst, Role::Staff).await?;
    let bell = notify::unread(ctx.handle(), &analyst, Role::Staff).await?;
    assert!(
        bell.iter().all(|notice| notice.id != first.id),
        "read on the bell"
    );
    notify::mark_read(ctx.handle(), &second.id, &analyst, Role::Staff).await?;
    let all = notify::messages_page(
        ctx.handle(),
        &analyst,
        &xlarge_platform::page::Page {
            cursor: None,
            limit: Some(10),
            query: None,
        },
    )
    .await?;
    assert!(
        all.rows.iter().all(|sent| sent.read_at.is_some()),
        "read in Messages: {all:?}"
    );

    // Nobody else reads them.
    let theirs = notify::messages_page(
        ctx.handle(),
        &other,
        &xlarge_platform::page::Page {
            cursor: None,
            limit: Some(10),
            query: None,
        },
    )
    .await?;
    assert_eq!(theirs.rows.len(), 1);
    assert_ne!(theirs.rows[0].id, first.id);
    Ok(())
}

#[test]
fn an_agent_reads_a_notice_without_the_names_on_it() {
    // A28, kept by spec 075: a notice names people (who sent it, and the name
    // its words carry); an agent shown tools' answers masked sees neither.
    for name in [
        "notify.list",
        "notify.all",
        "notify.open",
        "notify.messages",
    ] {
        let def = xlarge_platform::actions::definitions()
            .into_iter()
            .find(|def| def.name == name)
            .unwrap_or_else(|| panic!("{name} is defined"));
        for field in ["sender", "params"] {
            assert!(
                def.personal.contains(&field),
                "{name} does not call {field} personal"
            );
        }
    }
}

#[tokio::test]
async fn a_workspace_from_the_version_before_keeps_its_notices() -> Result<()> {
    // Version 33 gave a notice its sender (spec 075). A workspace at 32, its
    // notices without one, is brought forward and loses none of them.
    let (_db, ctx) = ready().await?;
    let owner = identity::get_user(ctx.handle(), "owner@example.com")
        .await?
        .id;
    let kept = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.clone()), "samples.overdue"),
    )
    .await?
    .expect("raised");
    ctx.handle()
        .conn()
        .query(format!(
            "REMOVE FIELD sender ON notification;
             UPDATE type::record('{table}', 'identity') SET version = $before, fingerprint = NONE;",
            table = xlarge_platform::schema::VERSION_TABLE
        ))
        .bind(("before", identity::SCHEMA_VERSION - 1))
        .await?
        .check()?;
    identity::migrate(ctx.handle()).await?;
    assert_eq!(
        xlarge_platform::schema::current_version(ctx.handle(), "identity").await?,
        Some(identity::SCHEMA_VERSION)
    );
    let bell = notify::unread(ctx.handle(), &owner, Role::Owner).await?;
    assert!(
        bell.iter()
            .any(|notice| notice.id == kept.id && notice.sender.is_none())
    );
    let sent = notify::raise(
        ctx.handle(),
        Message::to(To::Person(owner.clone()), "notify.broadcast").sent_by(owner.clone()),
    )
    .await?
    .expect("raised");
    assert_eq!(sent.sender.as_deref(), Some(owner.as_str()));
    Ok(())
}

#[tokio::test]
async fn a_deleted_account_leaves_what_it_sent_said_by_nobody() -> Result<()> {
    // Spec 075 with spec 030: who sent a notice is personal. When the sender
    // deletes their account the notice stays with the person it was for, on
    // their bell, without the account or the name, and leaves their Messages.
    let (_db, ctx) = ready().await?;
    let writer = a_person(&ctx, "writer@example.com", "Writer", Role::Manager).await?;
    let reader = a_person(&ctx, "reader@example.com", "Reader", Role::Staff).await?;
    let sent = notify::raise(
        ctx.handle(),
        Message::to(To::Person(reader.clone()), "notify.broadcast")
            .with(serde_json::json!({ "from": "Writer", "title": "Drill", "text": "At three" }))
            .sent_by(writer.clone()),
    )
    .await?
    .expect("raised");

    identity::delete_account(ctx.handle(), &writer).await?;

    let bell = notify::unread(ctx.handle(), &reader, Role::Staff).await?;
    let kept = bell
        .iter()
        .find(|notice| notice.id == sent.id)
        .expect("still theirs");
    assert!(kept.sender.is_none(), "{kept:?}");
    let params = kept.params.clone().unwrap_or_default();
    assert!(params.get("from").is_none(), "{params}");
    assert_eq!(params["text"], "At three");
    let page = xlarge_platform::page::Page {
        cursor: None,
        limit: Some(10),
        query: None,
    };
    assert!(
        notify::messages_page(ctx.handle(), &reader, &page)
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

/// A notice to a role about a company's record is for those of that role in
/// that company; one that names no company is for everybody of the role. A
/// shipped rule names the company in its rows' `company_id`.
#[tokio::test]
async fn a_notice_to_a_role_is_for_that_role_in_its_company() -> Result<()> {
    let (db, ctx) = ready().await?;
    let handle = ctx.handle();
    handle
        .conn()
        .query("CREATE company:south SET name = 'South'")
        .await?
        .check()?;
    let mut people = Vec::new();
    for company in ["the", "south"] {
        let email = format!("{company}@example.com");
        let person = identity::create_user(
            handle,
            NewUser {
                email: email.clone(),
                name: company.into(),
                role: Role::Manager,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        identity::add_company_member(handle, company, &person.id).await?;
        let grant = identity::sign_in(handle, &email, "a long enough password").await?;
        people.push(Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?);
    }
    let [north, south] = &people[..] else {
        panic!("two people");
    };

    let to = || To::Role(Role::Manager);
    notify::raise(handle, Message::to(to(), "of.everybody")).await?;
    let ours = notify::raise(handle, Message::to(to(), "of.south").in_company("south"))
        .await?
        .expect("raised");
    let mut rule = overdue_rule();
    rule.query =
        "SELECT record::id(id) AS id, 'the' AS company_id FROM sample WHERE code = 'S-1'".into();
    notify::put_rule(handle, rule).await?;
    assert_eq!(notify::evaluate(&ctx).await?.raised, 1);

    let codes = |rows: Vec<notify::Notification>| {
        let mut codes: Vec<String> = rows.into_iter().map(|row| row.code).collect();
        codes.sort();
        codes
    };
    for (person, expected) in [
        (north, ["of.everybody", "samples.overdue"]),
        (south, ["of.everybody", "of.south"]),
    ] {
        assert_eq!(
            codes(notify::unread(person.handle(), person.actor(), Role::Manager).await?),
            expected
        );
        assert_eq!(
            codes(everything(person, person.actor(), Role::Manager).await?),
            expected
        );
    }
    assert!(
        notify::open(north.handle(), &ours.id, north.actor(), Role::Manager)
            .await
            .is_err(),
        "another company's notice is not there"
    );
    notify::mark_all_read(north.handle(), north.actor(), Role::Manager).await?;
    assert_eq!(
        codes(notify::unread(south.handle(), south.actor(), Role::Manager).await?),
        ["of.south"],
        "somebody of the first company reads their own away"
    );
    Ok(())
}

/// A company may have nobody of the role a notice is for, nor above it, or
/// nobody who can sign in any more. The owner is told then, in whichever
/// company they are, and the managers of another company are not.
#[tokio::test]
async fn a_notice_nobody_of_its_company_reads_is_the_owner_s() -> Result<()> {
    let (db, ctx) = ready().await?;
    let handle = ctx.handle();
    let one = |said: Option<notify::Notification>| {
        let said = said.expect("raised");
        (said.role.unwrap_or_default(), said.code)
    };
    // With one company nobody is asked about: it is the role's.
    let alone = Message::to(To::Role(Role::Manager), "of.one").in_company("the");
    assert_eq!(
        one(notify::raise(handle, alone).await?),
        ("manager".to_string(), "of.one".to_string())
    );
    handle
        .conn()
        .query("CREATE company:south SET name = 'South'")
        .await?
        .check()?;
    let mut people = Vec::new();
    for (email, role, company) in [
        ("north@example.com", Role::Manager, "the"),
        ("staff@example.com", Role::Staff, "south"),
        ("manager@example.com", Role::Manager, "south"),
    ] {
        let person = identity::create_user(
            handle,
            NewUser {
                email: email.into(),
                name: "Somebody".into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        identity::add_company_member(handle, company, &person.id).await?;
        people.push(person.id);
    }
    let owner = identity::get_user(handle, "owner@example.com").await?.id;
    identity::add_company_member(handle, "the", &owner).await?;

    let south = |code: &'static str| {
        Message::to(To::Role(Role::Manager), code)
            .in_company("south")
            .once_about("south", code)
    };
    assert_eq!(
        one(notify::raise(handle, south("of.managed")).await?).0,
        "manager"
    );
    handle
        .conn()
        .query("UPDATE type::record('app_user', $id) SET state = 'disabled'")
        .bind(("id", people[2].clone()))
        .await?
        .check()?;
    assert_eq!(
        one(notify::raise(handle, south("of.nobody")).await?).0,
        "owner"
    );
    assert!(
        notify::raise(handle, south("of.nobody")).await?.is_none(),
        "still said once"
    );

    for (email, role, expected) in [
        (
            "owner@example.com",
            Role::Owner,
            vec!["of.nobody", "of.one"],
        ),
        ("north@example.com", Role::Manager, vec!["of.one"]),
    ] {
        let grant = identity::sign_in(handle, email, "a long enough password").await?;
        let person = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
        let mut codes: Vec<String> = notify::unread(person.handle(), person.actor(), role)
            .await?
            .into_iter()
            .map(|row| row.code)
            .collect();
        codes.sort();
        assert_eq!(codes, expected, "{email}");
    }
    Ok(())
}
