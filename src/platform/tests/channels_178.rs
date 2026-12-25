//! Group channels (spec 178, B41): a team channel anybody may join and a
//! topic channel by invitation, their members, mentions, unread counts, and a
//! retention an admin may set, swept by the night's job against a fake clock.

use xlarge_platform::clock::Clock;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::notify;
use xlarge_platform::page::Page;
use xlarge_platform::talk;
use xlarge_platform::tenant::{self, NewTenant};

struct Workspace {
    db: Db,
    handle: Handle,
    ayse: String,
    mehmet: String,
    zeynep: String,
}

async fn workspace(at: &str) -> Result<Workspace> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(at).expect("an instant"));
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
    let mut ids = Vec::new();
    for (email, name) in [
        ("ayse@example.com", "Ayse Kaya"),
        ("mehmet@example.com", "Mehmet Demir"),
        ("zeynep@example.com", "Zeynep Ak"),
    ] {
        let user = identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: name.into(),
                role: Role::Staff,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        ids.push(user.id);
    }
    let zeynep = ids.pop().unwrap_or_default();
    let mehmet = ids.pop().unwrap_or_default();
    let ayse = ids.pop().unwrap_or_default();
    Ok(Workspace {
        db,
        handle,
        ayse,
        mehmet,
        zeynep,
    })
}

/// The channel notices one person has not read.
async fn told(handle: &Handle, person: &str) -> Result<Vec<notify::Notification>> {
    Ok(notify::unread(handle, person, Role::Staff)
        .await?
        .into_iter()
        .filter(|notice| notice.code == "talk.channel.mentioned")
        .collect())
}

#[tokio::test]
async fn a_team_channel_is_open_and_a_topic_channel_is_by_invitation() -> Result<()> {
    let w = workspace("2026-10-01T09:00:00Z").await?;

    let team = talk::create_channel(&w.handle, &w.ayse, "  Operations  ", None, "team").await?;
    assert_eq!(team.name, "Operations");
    assert_eq!(team.kind, "team");
    assert_eq!(talk::members(&w.handle, &team.id).await?.len(), 1);

    let topic = talk::create_channel(
        &w.handle,
        &w.ayse,
        "Month closing",
        Some("The nine days before the ledger closes."),
        "topic",
    )
    .await?;
    assert_eq!(topic.kind, "topic");

    // A team channel is listed for everybody, unjoined; a topic channel is
    // not listed for somebody who was not invited.
    let his = talk::channels(&w.handle, &w.mehmet).await?;
    assert_eq!(his.len(), 1);
    assert_eq!(his[0].id, team.id);
    assert!(!his[0].joined);
    assert_eq!(his[0].unread, 0);
    assert!(
        talk::channels(&w.handle, &w.ayse)
            .await?
            .iter()
            .any(|row| row.id == topic.id && row.joined)
    );

    // Joining a topic channel is refused; a member adds him.
    let refused = talk::join(&w.handle, &topic.id, &w.mehmet)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "talk.channel_invite_only");
    talk::join(&w.handle, &team.id, &w.mehmet).await?;
    talk::add_member(&w.handle, &topic.id, &w.mehmet).await?;
    assert!(talk::is_member(&w.handle, &team.id, &w.mehmet).await?);
    assert!(talk::is_member(&w.handle, &topic.id, &w.mehmet).await?);

    // A name and a kind are refused where they are wrong.
    assert_eq!(
        talk::create_channel(&w.handle, &w.ayse, "   ", None, "team")
            .await
            .unwrap_err()
            .code,
        "talk.channel_name_needed"
    );
    assert_eq!(
        talk::create_channel(&w.handle, &w.ayse, "One", None, "social")
            .await
            .unwrap_err()
            .code,
        "talk.channel_kind"
    );
    Ok(())
}

#[tokio::test]
async fn a_channel_counts_what_each_member_has_not_read_and_what_mentions_them() -> Result<()> {
    let w = workspace("2026-10-01T09:00:00Z").await?;
    let channel = talk::create_channel(&w.handle, &w.ayse, "Operations", None, "team").await?;
    talk::join(&w.handle, &channel.id, &w.mehmet).await?;

    // Ayse writes without naming him: one unread message, no mention.
    talk::write_channel(&w.handle, &w.ayse, &channel.id, "The truck left.", &[]).await?;
    let his = talk::channels(&w.handle, &w.mehmet)
        .await?
        .into_iter()
        .find(|row| row.id == channel.id)
        .expect("the channel");
    assert_eq!(his.unread, 1);
    assert_eq!(his.mentions, 0);
    assert_eq!(his.last.as_deref(), Some("The truck left."));

    // She names him: a second unread and the mention counted, and he is told.
    let written = talk::write_channel(
        &w.handle,
        &w.ayse,
        &channel.id,
        "Mehmet, check the dock.",
        std::slice::from_ref(&w.mehmet),
    )
    .await?;
    assert_eq!(written.told, std::slice::from_ref(&w.mehmet));
    talk::tell_mentions(&w.handle, &w.ayse, "Ayse Kaya", &channel.id, &written.told).await;
    let his = talk::channels(&w.handle, &w.mehmet)
        .await?
        .into_iter()
        .find(|row| row.id == channel.id)
        .expect("the channel");
    assert_eq!(his.unread, 2);
    assert_eq!(his.mentions, 1);
    let bell = told(&w.handle, &w.mehmet).await?;
    assert_eq!(bell.len(), 1);
    let link = format!("channel:c_{}", channel.id);
    assert_eq!(bell[0].link.as_deref(), Some(link.as_str()));

    // He reads it: both counts are nought and the notice is read.
    talk::channel_seen(&w.handle, &channel.id, &w.mehmet).await?;
    let his = talk::channels(&w.handle, &w.mehmet)
        .await?
        .into_iter()
        .find(|row| row.id == channel.id)
        .expect("the channel");
    assert_eq!(his.unread, 0);
    assert_eq!(his.mentions, 0);
    assert!(told(&w.handle, &w.mehmet).await?.is_empty());

    // Only a member may write, and only a member may be named.
    let outsider = talk::write_channel(&w.handle, &w.zeynep, &channel.id, "Hello?", &[])
        .await
        .unwrap_err();
    assert_eq!(outsider.code, "talk.channel_not_a_member");
    let stranger = talk::write_channel(
        &w.handle,
        &w.ayse,
        &channel.id,
        "Zeynep, look.",
        std::slice::from_ref(&w.zeynep),
    )
    .await
    .unwrap_err();
    assert_eq!(stranger.code, "talk.mention_not_member");

    // The page reads newest first, like every conversation's.
    let page = talk::page(&w.handle, &channel.id, &Page::default()).await?;
    let texts: Vec<_> = page
        .rows
        .iter()
        .map(|said| said.text.clone().unwrap_or_default())
        .collect();
    assert_eq!(texts, ["Mehmet, check the dock.", "The truck left."]);
    Ok(())
}

#[tokio::test]
async fn channel_messages_have_no_end_until_an_admin_sets_one() -> Result<()> {
    let w = workspace("2026-10-01T09:00:00Z").await?;
    let channel = talk::create_channel(&w.handle, &w.ayse, "Operations", None, "team").await?;
    talk::write_channel(&w.handle, &w.ayse, &channel.id, "An old message.", &[]).await?;

    // No retention: the night's job, two years on by the workspace clock,
    // deletes nothing. `talk.forget` is that job; it reads `ctx.now()`.
    assert_eq!(talk::channel_years(&w.handle).await?, None);
    w.db.set_clock(Clock::fixed("2028-10-01T09:00:00Z").expect("an instant"));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        0
    );
    assert_eq!(
        talk::page(&w.handle, &channel.id, &Page::default())
            .await?
            .rows
            .len(),
        1
    );

    // One year, and the message is not yet a year old.
    w.db.set_clock(Clock::fixed("2026-10-01T09:00:00Z").expect("an instant"));
    assert_eq!(talk::set_channel_years(&w.handle, Some(1)).await?, Some(1));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        0
    );
    // The day it turns a year old it is still kept: the sweep deletes what is
    // strictly older.
    w.db.set_clock(Clock::fixed("2027-10-01T09:00:00Z").expect("an instant"));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        0
    );
    // The next day it goes. The channel and its member stay.
    w.db.set_clock(Clock::fixed("2027-10-02T09:00:00Z").expect("an instant"));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        1
    );
    assert!(talk::channel(&w.handle, &channel.id).await.is_ok());
    assert!(talk::is_member(&w.handle, &channel.id, &w.ayse).await?);
    assert!(
        talk::page(&w.handle, &channel.id, &Page::default())
            .await?
            .rows
            .is_empty()
    );

    // A message written on this day stays under a two-year retention, and
    // goes the day it is older than those two years.
    talk::write_channel(&w.handle, &w.ayse, &channel.id, "A new message.", &[]).await?;
    assert_eq!(talk::set_channel_years(&w.handle, Some(2)).await?, Some(2));
    w.db.set_clock(Clock::fixed("2029-10-01T09:00:00Z").expect("an instant"));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        0
    );
    assert_eq!(
        talk::page(&w.handle, &channel.id, &Page::default())
            .await?
            .rows
            .len(),
        1
    );
    w.db.set_clock(Clock::fixed("2029-10-03T09:00:00Z").expect("an instant"));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        1
    );

    // Clearing the retention keeps what is written, however far the clock moves.
    talk::write_channel(&w.handle, &w.ayse, &channel.id, "Kept.", &[]).await?;
    assert_eq!(talk::set_channel_years(&w.handle, None).await?, None);
    w.db.set_clock(Clock::fixed("2040-01-01T09:00:00Z").expect("an instant"));
    assert_eq!(
        talk::forget(&w.handle, w.handle.now(), 10).await?.messages,
        0
    );
    assert_eq!(
        talk::page(&w.handle, &channel.id, &Page::default())
            .await?
            .rows
            .len(),
        1
    );
    for bad in [0, 51] {
        let refused = talk::set_channel_years(&w.handle, Some(bad))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "talk.channel_years_out_of_range");
    }
    Ok(())
}

/// A channel message written before `at_ns` existed has no nanosecond
/// companion, and `channels` ranges on it: the row is not counted until the
/// schema's recompute fills it (ADR 0043).
#[tokio::test]
async fn a_channel_message_from_before_at_ns_is_counted_after_the_recompute() -> Result<()> {
    let w = workspace("2026-10-01T09:00:00Z").await?;
    let channel = talk::create_channel(&w.handle, &w.ayse, "Operations", None, "team").await?;
    talk::join(&w.handle, &channel.id, &w.mehmet).await?;

    // Recreate the old table layout before writing the message.
    w.handle
        .conn()
        .query(
            "REMOVE INDEX channel_message_at ON channel_message;
             REMOVE FIELD at_ns ON channel_message;",
        )
        .await?
        .check()?;
    talk::write_channel(&w.handle, &w.ayse, &channel.id, "The truck left.", &[]).await?;
    let missing: Vec<serde_json::Value> = w
        .handle
        .conn()
        .query("SELECT at_ns FROM channel_message WHERE at_ns = NONE")
        .await?
        .take(0)?;
    assert_eq!(missing.len(), 1);

    // Upgrade a workspace last stamped by identity version 105.
    w.handle
        .conn()
        .query(format!(
            "UPDATE type::record('{table}', 'identity')
             SET version = 105, fingerprint = NONE",
            table = xlarge_platform::schema::VERSION_TABLE
        ))
        .await?
        .check()?;
    assert!(identity::migrate(&w.handle).await?);

    let his = talk::channels(&w.handle, &w.mehmet)
        .await?
        .into_iter()
        .find(|row| row.id == channel.id)
        .expect("the channel");
    assert_eq!(his.unread, 1);
    assert_eq!(his.last.as_deref(), Some("The truck left."));
    Ok(())
}

/// The list used to read membership, the last message and the unread counts
/// once per channel. That holds the door's allowance for the whole list.
#[test]
fn a_channel_list_is_one_read() {
    let source = include_str!("../src/talk.rs");
    let start = source.find("pub async fn channels(").expect("channels");
    let end = source[start..]
        .find("struct ChannelListRow")
        .map(|at| start + at)
        .expect("the row after channels");
    let body = &source[start..end];
    assert_eq!(
        body.matches(".query(").count(),
        1,
        "the channel list still reads more than once"
    );
    assert!(
        !body.contains("is_member(") && !body.contains("unread_counts("),
        "the channel list still reads once per channel"
    );
}
