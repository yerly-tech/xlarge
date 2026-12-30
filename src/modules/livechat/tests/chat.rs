//! A site chat (spec 178, B42): a visitor opens a conversation, writes, an
//! operator answers, the transcript is mailed once a minute, and the rate
//! limit holds.

use chrono::{Duration, Utc};
use xlarge_module_livechat::chat;
use xlarge_module_livechat::model::{BotAnswer, Closing, Opening, Rating, Said, SettingsChange};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::test_support::deadline;

async fn workspace(db: &Db) -> Result<Handle> {
    xlarge_platform::tenant::create(
        db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(db, "acme", "livechat", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::tenant::migrate(db).await?;
    identity::migrate(&handle).await?;
    xlarge_module_livechat::migrate(&handle).await?;
    Ok(handle)
}

async fn owner(db: &Db, handle: &Handle) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: "olga@example.com".into(),
            name: "Olga".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, "olga@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// The bodies of the mails of one kind, oldest first.
async fn mail_bodies(handle: &Handle, kind: &str) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT body, created_at FROM mail WHERE kind = $kind ORDER BY created_at")
        .bind(("kind", kind.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<serde_json::Value> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(rows
        .iter()
        .filter_map(|row| row["body"].as_str().map(str::to_string))
        .collect())
}

async fn channels(handle: &Handle) -> Result<i64> {
    let mut found = handle
        .conn()
        .query("RETURN count(SELECT id FROM channel)")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let count: Option<i64> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(count.unwrap_or(0))
}

async fn online(owner: &Ctx) -> Result<()> {
    chat::set_settings(
        owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    Ok(())
}

fn refused(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

#[tokio::test]
async fn a_visitor_opens_one_channel_and_the_widget_says_who_is_on() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: Some("Ask us anything".into()),
            offline_text: Some("We answer in the morning".into()),
            bot: None,
        },
    )
    .await?;
    let kept = chat::set_settings(
        &owner,
        SettingsChange {
            id: Some("the".into()),
            version: 1,
            online: Some(false),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    assert!(!kept.online);
    assert_eq!(kept.welcome, "Ask us anything");
    assert_eq!(kept.offline_text, "We answer in the morning");
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: kept.version,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(
        &handle,
        Opening {
            name: Some("Ayse".into()),
            email: Some("ayse@example.com".into()),
            text: Some("Do you deliver to Izmir?".into()),
        },
        Utc::now(),
    )
    .await?;
    assert!(opened.online);
    assert_eq!(opened.state, "open");
    assert_eq!(opened.welcome, "Ask us anything");

    let by_token = chat::chat_for_token(&handle, &opened.token).await?;
    assert!(by_token.open);
    assert_eq!(by_token.conversation.id, opened.id);
    assert_eq!(by_token.items.len(), 1);
    assert_eq!(by_token.items[0].from, "visitor");
    assert_eq!(by_token.items[0].text, "Do you deliver to Izmir?");

    let answered = chat::reply(
        &owner,
        Said {
            id: opened.id.clone(),
            text: "Yes, every weekday.".into(),
        },
    )
    .await?;
    assert_eq!(answered.items.len(), 2);
    assert_eq!(answered.items[1].from, "operator");
    assert_eq!(answered.items[1].text, "Yes, every weekday.");

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/chat.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let shown = control("transcript");
    let allowed = |chat: &xlarge_module_livechat::model::Chat| {
        serde_json::json!({"livechat":chat})
            .pointer(shown["when"].as_str().expect("visibility"))
            .and_then(|v| v.as_bool())
    };
    assert_eq!(allowed(&chat::get(&handle, &opened.id).await?), Some(true));
    let mail = chat::transcript(&owner, &opened.id, Utc::now(), "tr").await?;
    assert!(mail);
    let current = chat::get(&handle, &opened.id).await?;
    let closed = chat::close(&owner, &opened.id, current.conversation.version).await?;
    assert_eq!(allowed(&closed), Some(false));

    let mut found = handle
        .conn()
        .query("SELECT VALUE body FROM mail WHERE kind = 'livechat_transcript'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let bodies: Vec<String> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    // turkish-on-purpose: this transcript was requested in Turkish.
    assert!(
        bodies[0].contains("Siz: Do you deliver to Izmir?"),
        "{bodies:?}"
    );
    assert!(
        bodies[0].contains("Görevli: Yes, every weekday."),
        "{bodies:?}"
    );
    assert!(
        bodies[0].starts_with("Siz:") || bodies[0].contains("\nSiz:"),
        "{bodies:?}"
    );
    refused(
        chat::transcript(&owner, &opened.id, Utc::now(), "tr").await,
        "livechat.too_fast",
    );
    Ok(())
}

/// A retry in the same minute, before the stamp is kept, does not queue a
/// second transcript. The once-key is the conversation and the minute.
#[tokio::test]
async fn a_transcript_retry_in_the_same_minute_queues_one_mail() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(
        &handle,
        Opening {
            name: Some("Ayse".into()),
            email: Some("ayse@example.com".into()),
            text: Some("Do you deliver to Izmir?".into()),
        },
        Utc::now(),
    )
    .await?;
    let now = chrono::DateTime::parse_from_rfc3339("2026-10-15T10:00:10Z")
        .expect("a minute")
        .with_timezone(&Utc);
    assert!(chat::transcript(&owner, &opened.id, now, "en").await?);
    // The stamp is written after the mail is queued. A retry that does not
    // see it yet must still find the mail already there.
    handle
        .conn()
        .query(
            "UPDATE type::record('livechat_conversation', $id)
             SET transcript_at = NONE, version = version + 1",
        )
        .bind(("id", opened.id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let later = now + Duration::seconds(1);
    assert!(chat::transcript(&owner, &opened.id, later, "en").await?);
    let mut found = handle
        .conn()
        .query("SELECT id FROM mail WHERE kind = 'livechat_transcript'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<serde_json::Value> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(
        rows.len(),
        1,
        "a retry queued a second transcript: {rows:?}"
    );
    Ok(())
}

/// A chat longer than one page is read to the end, and past the cap the
/// caller is told instead of being shown a silent prefix.
#[tokio::test]
async fn a_long_chat_follows_the_message_cursor_until_the_cap() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(&handle, Opening::default(), Utc::now()).await?;
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(channel) FROM ONLY type::record('livechat_conversation', $id)",
        )
        .bind(("id", opened.id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let channel: Option<String> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let channel = channel.expect("the conversation's channel");
    // One more than the largest page, so a reader that stops at the first
    // page is short.
    for n in 0..201 {
        xlarge_platform::talk::write_channel_as_visitor(&handle, &channel, &format!("line {n}"))
            .await?;
    }
    let seen = chat::chat_for_token(&handle, &opened.token).await?;
    assert_eq!(seen.items.len(), 201);
    for n in 201..=chat::MESSAGE_CAP {
        xlarge_platform::talk::write_channel_as_visitor(&handle, &channel, &format!("line {n}"))
            .await?;
    }
    refused(
        chat::chat_for_token(&handle, &opened.token).await,
        "livechat.too_many",
    );
    Ok(())
}

#[tokio::test]
async fn the_offline_form_keeps_the_message_and_a_closed_chat_takes_none() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(false),
            welcome: None,
            offline_text: Some("Leave a message".into()),
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(
        &handle,
        Opening {
            name: Some("Sam".into()),
            email: None,
            text: Some("Call me tomorrow".into()),
        },
        Utc::now(),
    )
    .await?;
    assert!(!opened.online);
    assert_eq!(opened.state, "offline");
    let chat = chat::chat_for_token(&handle, &opened.token).await?;
    assert!(chat.open);
    assert_eq!(chat.items.len(), 1);
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/chat.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let data = serde_json::json!({"livechat":chat::get(&handle,&opened.id).await?});
    assert_eq!(
        data.pointer(control("transcript")["when"].as_str().expect("visibility")),
        Some(&serde_json::json!(false))
    );
    assert_eq!(chat.conversation.state, "offline");

    let closed = chat::close(&owner, &opened.id, chat.conversation.version).await?;
    assert_eq!(closed.conversation.state, "closed");
    assert!(!closed.open);
    let renewed = chat::say(&handle, &opened.token, "Are you there?", Utc::now()).await?;
    assert_ne!(renewed.id, opened.id);
    assert_ne!(renewed.token, opened.token);
    assert_eq!(
        chat::chat_for_token(&handle, &opened.token)
            .await?
            .conversation
            .state,
        "closed"
    );
    assert_eq!(
        chat::chat_for_token(&handle, &renewed.token).await?.items[0].text,
        "Are you there?"
    );
    refused(
        chat::reply(
            &owner,
            Said {
                id: opened.id.clone(),
                text: "This must not reopen the conversation.".into(),
            },
        )
        .await,
        "livechat.closed",
    );
    refused(
        chat::transcript(&owner, &opened.id, Utc::now(), "en").await,
        "livechat.no_address",
    );
    Ok(())
}

#[tokio::test]
async fn a_visitor_gets_twenty_messages_a_minute_and_no_more() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(&handle, Opening::default(), Utc::now()).await?;
    let later = Utc::now();
    for index in 0..20 {
        chat::say(&handle, &opened.token, &format!("message {index}"), later).await?;
    }
    refused(
        chat::say(&handle, &opened.token, "one too many", later).await,
        "livechat.too_fast",
    );
    let next_minute = later + Duration::seconds(61);
    chat::say(&handle, &opened.token, "a new minute", next_minute).await?;
    let by_token = chat::chat_for_token(&handle, &opened.token).await?;
    assert_eq!(by_token.items.len(), 21);
    let _ = Closing {
        id: opened.id,
        version: by_token.conversation.version,
    };
    Ok(())
}

/// Twenty new chats in one minute are kept. The twenty-first, at the same
/// instant, is refused, and a minute later a new one is kept.
#[tokio::test]
async fn twenty_new_chats_a_minute_and_no_more() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let now = Utc::now();
    for _ in 0..chat::OPENS_A_MINUTE {
        chat::open(&handle, Opening::default(), now).await?;
    }
    refused(
        chat::open(&handle, Opening::default(), now).await,
        "livechat.too_fast",
    );
    let next = now + Duration::seconds(61);
    chat::open(&handle, Opening::default(), next).await?;
    Ok(())
}

/// Eight visitors opening at the last slot must not all land. The count
/// moves inside the create, so only one more chat is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_opens_at_the_last_slot_keep_one() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let now = Utc::now();
    for _ in 0..(chat::OPENS_A_MINUTE - 1) {
        chat::open(&handle, Opening::default(), now).await?;
    }
    let mut sessions = Vec::new();
    for _ in 0..8 {
        sessions.push(handle.own_session().await?);
    }
    let mut tasks = Vec::new();
    for session in sessions {
        tasks.push(tokio::spawn(async move {
            chat::open(&session, Opening::default(), now).await
        }));
    }
    let mut kept = 0;
    let mut refused_fast = 0;
    for task in tasks {
        match task.await.expect("an open panicked") {
            Ok(_) => kept += 1,
            Err(err) if err.code == "livechat.too_fast" => refused_fast += 1,
            Err(err) => panic!("expected the cap, got {err:?}"),
        }
    }
    assert_eq!(kept, 1, "more than one chat took the last slot");
    assert_eq!(refused_fast, 7);
    assert_eq!(
        chat::conversations(&handle, None, None).await?.len(),
        chat::OPENS_A_MINUTE as usize
    );
    Ok(())
}

#[test]
fn a_say_or_a_choice_longer_than_the_visitor_sees_is_refused() {
    let say = format!("say: {}", "a".repeat(501));
    refused(chat::parse_bot(&say), "livechat.bot_script");
    let choice = format!("choice: Which? | {} | other", "b".repeat(81));
    refused(chat::parse_bot(&choice), "livechat.bot_script");
    let prompt = format!("choice: {} | one | two", "c".repeat(501));
    refused(chat::parse_bot(&prompt), "livechat.bot_script");
    let kept = chat::parse_bot(&format!(
        "say: {}\nchoice: Which? | {} | other",
        "a".repeat(500),
        "b".repeat(80)
    ))
    .expect("the limit is kept");
    assert_eq!(kept[0].text.chars().count(), 500);
    assert_eq!(kept[1].choices[0].chars().count(), 80);
}

#[test]
fn the_widget_button_is_the_dictionary_word() {
    let english = chat::widget_script("en");
    assert!(english.contains("a.textContent = \"Chat\";"), "{english}");
    assert!(english.contains("'/chat'"), "{english}");
    assert!(!english.contains("http://"), "{english}");
    assert!(!english.contains("https://"), "{english}");
    let turkish = chat::widget_script("tr");
    assert!(turkish.contains("a.textContent = \"Sohbet\";"), "{turkish}");
    let german = chat::widget_script("de");
    assert!(german.contains("a.textContent = \"Chat\";"), "{german}");
}

#[tokio::test]
async fn a_written_bot_runs_before_a_person_and_hands_over_with_the_transcript() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;

    // A line the bot does not know is refused, not skipped.
    refused(
        chat::set_settings(
            &owner,
            SettingsChange {
                id: None,
                version: 0,
                online: Some(false),
                welcome: None,
                offline_text: None,
                bot: Some("dance: wildly".into()),
            },
        )
        .await,
        "livechat.bot_script",
    );

    let kept = chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(false),
            welcome: Some("Welcome aboard".into()),
            offline_text: Some("We answer in the morning".into()),
            bot: Some(
                "say: Welcome to the site\n\
                 choice: What is it about? | Sales | Support\n\
                 email: Your e-mail\n\
                 handover"
                    .into(),
            ),
        },
    )
    .await?;
    assert!(kept.bot.contains("handover"));

    let opened = chat::open(
        &handle,
        Opening {
            name: Some("Ayse".into()),
            email: None,
            text: Some("I have a question".into()),
        },
        Utc::now(),
    )
    .await?;
    let chat = chat::chat_for_token(&handle, &opened.token).await?;
    let step = chat.bot.expect("the first step");
    assert_eq!(step.kind, "message");
    assert_eq!(step.text, "Welcome to the site");

    let chat = chat::bot_answer(
        &handle,
        &opened.token,
        xlarge_module_livechat::model::BotAnswer {
            choice: None,
            text: None,
        },
        Utc::now(),
    )
    .await?;
    let step = chat.bot.expect("the choice");
    assert_eq!(step.kind, "choice");
    assert_eq!(step.choices, vec!["Sales", "Support"]);

    let chat = chat::bot_answer(
        &handle,
        &opened.token,
        xlarge_module_livechat::model::BotAnswer {
            choice: Some(9),
            text: None,
        },
        Utc::now(),
    )
    .await
    .expect_err("a choice that is not offered");
    assert_eq!(chat.code, "livechat.bot_choice");

    let chat = chat::bot_answer(
        &handle,
        &opened.token,
        xlarge_module_livechat::model::BotAnswer {
            choice: Some(1),
            text: None,
        },
        Utc::now(),
    )
    .await?;
    let step = chat.bot.expect("the e-mail step");
    assert_eq!(step.kind, "email");

    let chat = chat::bot_answer(
        &handle,
        &opened.token,
        xlarge_module_livechat::model::BotAnswer {
            choice: None,
            text: Some("ayse@example.com".into()),
        },
        Utc::now(),
    )
    .await?;
    assert!(chat.bot.is_none(), "the hand-over ended the script");
    assert_eq!(chat.conversation.state, "offline");
    assert!(chat.conversation.queued_at.is_some());
    assert_eq!(chat.conversation.email.as_deref(), Some("ayse@example.com"));
    let words: Vec<&str> = chat.items.iter().map(|item| item.text.as_str()).collect();
    assert!(words.contains(&"Support"), "{words:?}");
    assert!(words.contains(&"ayse@example.com"), "{words:?}");

    // Once a person is in, the visitor writes freely and the bot is over.
    chat::say(&handle, &opened.token, "Can somebody call me?", Utc::now()).await?;
    let chat = chat::chat_for_token(&handle, &opened.token).await?;
    let answered = chat::reply(
        &owner,
        Said {
            id: chat.conversation.id.clone(),
            text: "We will call you".into(),
        },
    )
    .await?;
    assert_eq!(
        answered.conversation.operator.as_deref(),
        Some(owner.actor())
    );

    // The rating opens when the conversation is closed, and is kept once.
    refused(
        chat::rate(
            &handle,
            &opened.token,
            xlarge_module_livechat::model::Rating {
                rating: "good".into(),
                note: None,
            },
            Utc::now(),
        )
        .await,
        "livechat.not_closed",
    );
    let closed = chat::close(
        &owner,
        &answered.conversation.id,
        answered.conversation.version,
    )
    .await?;
    assert_eq!(closed.conversation.state, "closed");
    refused(
        chat::rate(
            &handle,
            &opened.token,
            xlarge_module_livechat::model::Rating {
                rating: "lovely".into(),
                note: None,
            },
            Utc::now(),
        )
        .await,
        "livechat.bad_rating",
    );
    let rated = chat::rate(
        &handle,
        &opened.token,
        xlarge_module_livechat::model::Rating {
            rating: "good".into(),
            note: Some("Quick answer".into()),
        },
        Utc::now(),
    )
    .await?;
    assert_eq!(rated.conversation.rating.as_deref(), Some("good"));
    assert_eq!(
        rated.conversation.rating_note.as_deref(),
        Some("Quick answer")
    );
    let again = chat::rate(
        &handle,
        &opened.token,
        xlarge_module_livechat::model::Rating {
            rating: "bad".into(),
            note: None,
        },
        Utc::now(),
    )
    .await?;
    assert_eq!(again.conversation.rating.as_deref(), Some("good"));

    let report = chat::operator_report(&handle).await?;
    let row = report.first().expect("the operator's row");
    assert_eq!(row.operator, owner.actor());
    assert_eq!(row.chats, 1);
    assert_eq!(row.good, 1);
    assert_eq!(row.fine, 0);
    assert_eq!(row.bad, 0);
    Ok(())
}

/// The list after a bot handed over, with its transcript mailed and its rating
/// kept, is read the way the door reads a list: inside a sink, where the page's
/// row allowance is held until the answer is written. Counting each chat's
/// words with a list read of its own made the second wait on the first, and the
/// door cut the action at five seconds (found 2026-11-15).
#[tokio::test]
async fn the_list_after_a_handover_and_a_rating_is_one_read_and_fast() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(false),
            welcome: Some("Welcome aboard".into()),
            offline_text: Some("We answer in the morning".into()),
            bot: Some(
                "say: Welcome to the site\n\
                 choice: What is it about? | Sales | Support\n\
                 email: Your e-mail\n\
                 handover"
                    .into(),
            ),
        },
    )
    .await?;

    let handed_over = chat::open(
        &handle,
        Opening {
            name: Some("Handed over".into()),
            email: None,
            text: Some("A question".into()),
        },
        Utc::now(),
    )
    .await?;
    let step = chat::chat_for_token(&handle, &handed_over.token).await?;
    assert_eq!(step.bot.as_ref().expect("the first step").kind, "message");
    chat::bot_answer(
        &handle,
        &handed_over.token,
        BotAnswer::default(),
        Utc::now(),
    )
    .await?;
    chat::bot_answer(
        &handle,
        &handed_over.token,
        BotAnswer {
            choice: Some(1),
            text: None,
        },
        Utc::now(),
    )
    .await?;
    let handed = chat::bot_answer(
        &handle,
        &handed_over.token,
        BotAnswer {
            choice: None,
            text: Some("handed@example.com".into()),
        },
        Utc::now(),
    )
    .await?;
    assert_eq!(handed.conversation.state, "offline");
    assert!(handed.conversation.queued_at.is_some());
    assert!(chat::transcript(&owner, &handed.conversation.id, Utc::now(), "en").await?);
    let answered = chat::reply(
        &owner,
        Said {
            id: handed.conversation.id.clone(),
            text: "We will call you".into(),
        },
    )
    .await?;
    chat::close(
        &owner,
        &handed.conversation.id,
        answered.conversation.version,
    )
    .await?;
    let rated = chat::rate(
        &handle,
        &handed_over.token,
        Rating {
            rating: "good".into(),
            note: Some("Quick answer".into()),
        },
        Utc::now(),
    )
    .await?;
    assert_eq!(rated.conversation.rating.as_deref(), Some("good"));

    // A second chat, so the list has one conversation after another to count.
    let current = chat::settings(&handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: current.version,
            online: None,
            welcome: None,
            offline_text: None,
            bot: Some("say: Thanks, goodbye\nend".into()),
        },
    )
    .await?;
    let rater = chat::open(
        &handle,
        Opening {
            name: Some("Rater".into()),
            email: Some("rater@example.com".into()),
            text: Some("Rated chat".into()),
        },
        Utc::now(),
    )
    .await?;
    chat::bot_answer(&handle, &rater.token, BotAnswer::default(), Utc::now()).await?;
    let closed = chat::chat_for_token(&handle, &rater.token).await?;
    assert_eq!(closed.conversation.state, "closed");
    chat::rate(
        &handle,
        &rater.token,
        Rating {
            rating: "fine".into(),
            note: None,
        },
        Utc::now(),
    )
    .await?;

    let listed = tokio::time::timeout(deadline(2_000), async {
        let (listed, _page) =
            xlarge_platform::page::with_sink(chat::conversations(&handle, None, None)).await;
        listed
    })
    .await
    .expect("the conversation list must answer inside its deadline")?;
    assert_eq!(listed.len(), 2, "{listed:?}");
    let handed = listed
        .iter()
        .find(|row| row.name.as_deref() == Some("Handed over"))
        .expect("the chat the bot handed over");
    assert_eq!(handed.state, "closed");
    assert_eq!(handed.rating.as_deref(), Some("good"));
    assert_eq!(handed.messages, 4, "{handed:?}");
    let rater = listed
        .iter()
        .find(|row| row.name.as_deref() == Some("Rater"))
        .expect("the chat that was rated");
    assert_eq!(rater.rating.as_deref(), Some("fine"));
    assert_eq!(rater.messages, 1, "{rater:?}");
    Ok(())
}

#[tokio::test]
async fn an_operator_s_first_answer_stops_the_bot() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: Some("say: Welcome\nchoice: Which? | One | Two\nhandover".into()),
        },
    )
    .await?;
    let opened = chat::open(&handle, Opening::default(), Utc::now()).await?;
    let chat = chat::chat_for_token(&handle, &opened.token).await?;
    assert!(chat.bot.is_some());
    let answered = chat::reply(
        &owner,
        Said {
            id: chat.conversation.id.clone(),
            text: "A person is here now".into(),
        },
    )
    .await?;
    assert!(answered.bot.is_none());
    assert_eq!(answered.conversation.state, "open");
    assert!(answered.conversation.queued_at.is_some());
    assert_eq!(
        answered.conversation.operator.as_deref(),
        Some(owner.actor())
    );
    Ok(())
}

/// An end step closes the chat without putting it in the queue.
#[tokio::test]
async fn an_end_step_does_not_stamp_the_queue() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: Some("end".into()),
        },
    )
    .await?;
    let opened = chat::open(&handle, Opening::default(), Utc::now()).await?;
    let chat = chat::chat_for_token(&handle, &opened.token).await?;
    assert_eq!(chat.conversation.state, "closed");
    assert!(chat.conversation.queued_at.is_none());
    Ok(())
}

/// A chat an operator answered and nobody rated yet still counts.
#[tokio::test]
async fn an_unrated_chat_still_counts_for_its_operator() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(&handle, Opening::default(), Utc::now()).await?;
    chat::reply(
        &owner,
        Said {
            id: opened.id,
            text: "Hello".into(),
        },
    )
    .await?;
    let report = chat::operator_report(&handle).await?;
    let row = report.first().expect("the operator's row");
    assert_eq!(row.operator, owner.actor());
    assert_eq!(row.chats, 1);
    assert_eq!(row.good, 0);
    assert_eq!(row.fine, 0);
    assert_eq!(row.bad, 0);
    Ok(())
}

/// Two visitors writing at the twentieth slot must not both land. The count
/// moves inside the update, so the second one finds the minute full.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_says_at_the_cap_do_not_both_land() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let now = Utc::now();
    let opened = chat::open(&handle, Opening::default(), now).await?;
    for _ in 0..(chat::PER_MINUTE - 1) {
        chat::say(&handle, &opened.token, "steady", now).await?;
    }
    let mut sessions = Vec::new();
    for _ in 0..8 {
        sessions.push(handle.own_session().await?);
    }
    let mut tasks = Vec::new();
    for (index, session) in sessions.into_iter().enumerate() {
        let token = opened.token.clone();
        tasks.push(tokio::spawn(async move {
            chat::say(&session, &token, &format!("race {index}"), now).await
        }));
    }
    let mut kept = 0;
    let mut refused_fast = 0;
    for task in tasks {
        match task.await.expect("a say panicked") {
            Ok(_) => kept += 1,
            Err(err) if err.code == "livechat.too_fast" => refused_fast += 1,
            Err(err) => panic!("expected the cap, got {err:?}"),
        }
    }
    assert_eq!(kept, 1, "more than one message took the last slot");
    assert_eq!(refused_fast, 7);
    let seen = chat::chat_for_token(&handle, &opened.token).await?;
    assert_eq!(seen.items.len(), chat::PER_MINUTE as usize);
    Ok(())
}

/// Two ratings at once keep the first one. The loser is shown that rating,
/// not the word it tried to store.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn the_first_rating_is_the_one_kept() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: None,
        },
    )
    .await?;
    let opened = chat::open(&handle, Opening::default(), Utc::now()).await?;
    let chat = chat::chat_for_token(&handle, &opened.token).await?;
    chat::close(&owner, &opened.id, chat.conversation.version).await?;
    let words = ["good", "fine", "bad"];
    let mut tasks = Vec::new();
    for (index, word) in words.into_iter().cycle().take(8).enumerate() {
        let session = handle.own_session().await?;
        let token = opened.token.clone();
        let word = word.to_string();
        tasks.push(tokio::spawn(async move {
            chat::rate(
                &session,
                &token,
                Rating {
                    rating: word,
                    note: Some(format!("note {index}")),
                },
                Utc::now(),
            )
            .await
        }));
    }
    let mut seen = Vec::new();
    for task in tasks {
        let rated = task.await.expect("a rating panicked")?;
        seen.push(rated.conversation.rating.expect("a stored rating"));
    }
    let stored = chat::chat_for_token(&handle, &opened.token)
        .await?
        .conversation
        .rating
        .expect("the kept rating");
    assert!(
        seen.iter().all(|rating| rating == &stored),
        "a later rating replaced the first: {seen:?} stored {stored}"
    );
    Ok(())
}

/// A refused opening leaves no team channel behind: the channel is
/// made inside the gate's transaction, and the gate's no rolls it back.
#[tokio::test]
async fn a_refused_open_leaves_no_channel_behind() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    online(&owner).await?;
    let now = Utc::now();
    // The gate is full while the fast count sees no chat: the race in which
    // several visitors pass the count at the last slot.
    handle
        .guarded(
            "UPSERT type::record('livechat_open_gate', 'the') SET
                 company = type::record('company', 'the'),
                 opened = $cap, window_at = <datetime> $now;",
        )
        .bind("cap", chat::OPENS_A_MINUTE)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    let before = channels(&handle).await?;
    refused(
        chat::open(&handle, Opening::default(), now).await,
        "livechat.too_fast",
    );
    assert_eq!(
        channels(&handle).await?,
        before,
        "a refused open left its channel"
    );
    let opened = chat::open(&handle, Opening::default(), now + Duration::seconds(61)).await?;
    assert_eq!(channels(&handle).await?, before + 1, "{opened:?}");
    Ok(())
}

/// A visitor's ask for a transcript mails nothing they wrote to an address
/// nobody proved: a fixed text with a link goes first, one a day to
/// an address whichever chat asks, and the words follow once the link is
/// posted.
#[tokio::test]
async fn a_visitor_s_transcript_waits_for_the_address_to_be_proved() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    online(&owner).await?;
    let site = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let base = "https://acme.example";
    let opened = chat::open(
        &handle,
        Opening {
            name: None,
            email: Some("someone@example.com".into()),
            text: Some("Cheap pills at spam.example".into()),
        },
        Utc::now(),
    )
    .await?;
    let now = Utc::now();
    let words_sent = chat::visitor_transcript(&site, &opened.id, now, "en", base).await?;
    assert!(!words_sent, "the words went before the address was proved");
    assert!(
        mail_bodies(&handle, "livechat_transcript")
            .await?
            .is_empty(),
        "the words went before the address was proved"
    );
    let proofs = mail_bodies(&handle, "livechat_proof").await?;
    assert_eq!(proofs.len(), 1, "{proofs:?}");
    assert!(!proofs[0].contains("spam.example"), "{proofs:?}");
    let mark = format!("{base}/chat/transcript/confirm?t=");
    let secret = proofs[0]
        .split(&mark)
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a link")
        .to_string();

    // One mail a day to an address, whichever chat asks.
    let other = chat::open(
        &handle,
        Opening {
            name: None,
            email: Some("SomeOne@Example.com".into()),
            text: None,
        },
        now,
    )
    .await?;
    refused(
        chat::visitor_transcript(&site, &other.id, now, "en", base).await,
        "livechat.too_fast",
    );
    refused(
        chat::visitor_transcript(&site, &opened.id, now + Duration::hours(2), "en", base).await,
        "livechat.too_fast",
    );
    assert_eq!(mail_bodies(&handle, "livechat_proof").await?.len(), 1);

    // The link proves the address, and the words follow, once.
    chat::transcript_proved(&site, &secret, now, "en").await?;
    let words = mail_bodies(&handle, "livechat_transcript").await?;
    assert_eq!(words.len(), 1, "{words:?}");
    assert!(
        words[0].contains("Cheap pills at spam.example"),
        "{words:?}"
    );
    refused(
        chat::transcript_proved(&site, &secret, now, "en").await,
        "livechat.no_such_chat",
    );

    // A proved address is sent the words when its visitor asks again.
    let later = now + Duration::seconds(chat::TRANSCRIPT_WAIT + 1);
    assert!(chat::visitor_transcript(&site, &opened.id, later, "en", base).await?);
    assert_eq!(mail_bodies(&handle, "livechat_transcript").await?.len(), 2);
    Ok(())
}

/// A proof holds for the address it was mailed to: when the bot takes
/// another address, the words wait for that one to be proved.
#[tokio::test]
async fn a_new_address_from_the_bot_must_be_proved_again() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db).await?;
    let owner = owner(&db, &handle).await?;
    chat::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            online: Some(true),
            welcome: None,
            offline_text: None,
            bot: Some("email: Your e-mail\nemail: Your e-mail again\nhandover".into()),
        },
    )
    .await?;
    let site = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let base = "https://acme.example";
    let opened = chat::open(
        &handle,
        Opening {
            name: None,
            email: Some("first@example.com".into()),
            text: Some("Hello".into()),
        },
        Utc::now(),
    )
    .await?;
    let now = Utc::now();
    assert!(!chat::visitor_transcript(&site, &opened.id, now, "en", base).await?);
    let proof = mail_bodies(&handle, "livechat_proof").await?.remove(0);
    let secret = proof
        .split(&format!("{base}/chat/transcript/confirm?t="))
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a link")
        .to_string();
    chat::transcript_proved(&site, &secret, now, "en").await?;
    assert_eq!(mail_bodies(&handle, "livechat_transcript").await?.len(), 1);

    for address in ["first@example.com", "second@example.com"] {
        chat::bot_answer(
            &handle,
            &opened.token,
            BotAnswer {
                choice: None,
                text: Some(address.into()),
            },
            now,
        )
        .await?;
    }
    let later = now + Duration::seconds(chat::TRANSCRIPT_WAIT + 1);
    assert!(
        !chat::visitor_transcript(&site, &opened.id, later, "en", base).await?,
        "the words went to an address nobody proved"
    );
    assert_eq!(mail_bodies(&handle, "livechat_transcript").await?.len(), 1);
    assert_eq!(mail_bodies(&handle, "livechat_proof").await?.len(), 2);
    Ok(())
}
