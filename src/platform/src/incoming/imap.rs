use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde::Serialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::fence::{Fence, Fenced};
use super::landing::{One, land_one};
use super::letter::clean_id;
use super::settings::{Mailbox, password, place_of, row, security_of};
use super::state::{already_among, held_among, remember, waiting_for_an_app};

/// How large a message may be before it is left unread as unreadable.
pub(super) const LARGEST: usize = 8_000_000;
/// What one step of the talk around the messages may take from the server:
/// the greeting, the sign-in, the folder, one message's framing, the goodbye.
const TALK: usize = 64 * 1024;
/// What one message may take in the list a read starts with: its number,
/// size, date and `Message-ID`.
const LISTED_EACH: usize = 1024;
/// How long one step may take: connecting, signing in, one message.
const STEP_TIME: Duration = Duration::from_secs(30);

/// What one read of the mailbox did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fetched {
    pub landed: i64,
    pub skipped: i64,
    pub unmatched: i64,
    /// Not landed this time: past the read's limits, or to an app that is
    /// closed to this workspace. A later read takes them.
    pub waiting: i64,
    /// Not landed: waiting for the owner's word (`mail.waiting`), because no
    /// reader can tell on its own whether landing them is right. Never
    /// fetched until the owner decides.
    pub held: i64,
    /// Not landed: refused for a reason of its own, such as what it says or
    /// the address it came to. Later reads count it as held until
    /// the owner decides.
    pub failed: i64,
}

/// What one read of the mailbox may take. A message is fetched alone, one
/// after another, so the memory holds one message at a time; past `messages`
/// or `bytes` the rest waits for the next read.
#[derive(Debug, Clone)]
pub struct ReadLimits {
    /// How large one message may be. A larger one is never fetched, and is
    /// remembered as unreadable.
    pub largest: usize,
    /// How many messages one read fetches.
    pub messages: usize,
    /// How many bytes of messages one read fetches.
    pub bytes: usize,
    /// How many of the newest messages one read looks at.
    pub listed: usize,
}

impl Default for ReadLimits {
    /// The night's read.
    fn default() -> Self {
        Self {
            largest: LARGEST,
            messages: 200,
            bytes: 100_000_000,
            listed: 2_000,
        }
    }
}

/// Read the mailbox and land what has not landed yet, within the night's
/// limits. No mailbox is nothing to do, so the night's job stays quiet until
/// the owner enters one.
pub async fn fetch(ctx: &Ctx) -> Result<Fetched> {
    fetch_within(ctx, &ReadLimits::default()).await
}

/// The same read, within the limits given.
pub async fn fetch_within(ctx: &Ctx, limits: &ReadLimits) -> Result<Fetched> {
    let Some(mailbox) = row(ctx.handle()).await? else {
        return Ok(Fetched::default());
    };
    let port = u16::try_from(mailbox.port)
        .map_err(|_| AppError::new("mail.box_bad_port").on_field("port"))?;
    if security_of(&mailbox.security).is_none() {
        return Err(AppError::new("mail.box_bad_security").on_field("security"));
    }
    // Checked at every read, not only when it was entered: a name can move,
    // and a row can be older than the check.
    let place = place_of(&mailbox.host, port).await?;
    if mailbox.auth == "xoauth2" {
        let token =
            crate::mail_server::refresh_grant(ctx.handle(), &crate::egress::current(), ctx.now())
                .await?;
        read_mailbox(ctx, &mailbox, place, SignIn::Xoauth2(&token), limits).await
    } else {
        let Some(password) = password(ctx.handle()).await? else {
            return Err(AppError::new("mail.box_needs_password"));
        };
        read_mailbox(ctx, &mailbox, place, SignIn::Password(&password), limits).await
    }
}

fn down(err: impl std::fmt::Display) -> AppError {
    tracing::info!(error = %err, "the mailbox could not be read");
    AppError::new("mail.box_unreachable")
}

fn refused(err: impl std::fmt::Display) -> AppError {
    tracing::info!(error = %err, "the mailbox refused the account");
    AppError::new("mail.box_refused")
}

fn tls_connector() -> Result<tokio_rustls::TlsConnector> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|_| AppError::new("mail.box_unreachable"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(config)))
}

fn server_name(host: &str) -> Result<rustls::pki_types::ServerName<'static>> {
    rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| AppError::new("mail.box_bad_host").on_field("host"))
}

enum SignIn<'a> {
    Password(&'a str),
    Xoauth2(&'a str),
}

struct OauthToken {
    raw: Vec<u8>,
}

impl async_imap::Authenticator for OauthToken {
    type Response = Vec<u8>;

    fn process(&mut self, _challenge: &[u8]) -> Self::Response {
        self.raw.clone()
    }
}

/// One step of the read, within its time.
async fn within<T>(step: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(STEP_TIME, step)
        .await
        .map_err(|_| AppError::new("mail.box_unreachable"))?
}

/// Connect to the place checked, behind a fence that counts every byte the
/// server sends, and read.
async fn read_mailbox(
    ctx: &Ctx,
    mailbox: &Mailbox,
    place: SocketAddr,
    sign_in: SignIn<'_>,
    limits: &ReadLimits,
) -> Result<Fetched> {
    let listed = limits.listed.max(1).saturating_mul(LISTED_EACH);
    let total = limits
        .bytes
        .saturating_add(limits.largest)
        .saturating_add(listed)
        .saturating_add(limits.messages.saturating_add(4).saturating_mul(TALK));
    let fence = Fence::new(total, TALK);
    let tcp = within(async { tokio::net::TcpStream::connect(place).await.map_err(down) }).await?;
    let tcp = Fenced::new(tcp, Arc::clone(&fence));
    let host = mailbox.host.as_str();
    match mailbox.security.as_str() {
        "none" => {
            let client = async_imap::Client::new(tcp);
            pull(ctx, client, true, mailbox, sign_in, &fence, limits).await
        }
        "tls" => {
            let tls = within(async {
                tls_connector()?
                    .connect(server_name(host)?, tcp)
                    .await
                    .map_err(down)
            })
            .await?;
            let client = async_imap::Client::new(tls);
            pull(ctx, client, true, mailbox, sign_in, &fence, limits).await
        }
        "starttls" => {
            let tls = within(upgrade(host, tcp)).await?;
            let client = async_imap::Client::new(tls);
            pull(ctx, client, false, mailbox, sign_in, &fence, limits).await
        }
        _ => Err(AppError::new("mail.box_bad_security").on_field("security")),
    }
}

/// Greeting, then `STARTTLS`, then the same socket wrapped in TLS. The
/// greeting is not sent again.
async fn upgrade(
    host: &str,
    tcp: Fenced<tokio::net::TcpStream>,
) -> Result<tokio_rustls::client::TlsStream<Fenced<tokio::net::TcpStream>>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut client = async_imap::Client::new(tcp);
    client.read_response().await.map_err(down)?;
    let mut tcp = client.into_inner();
    tcp.write_all(b"A001 STARTTLS\r\n").await.map_err(down)?;
    let mut reader = BufReader::new(tcp);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let read = reader.read_until(b'\n', &mut buf).await.map_err(down)?;
        if read == 0 {
            return Err(AppError::new("mail.box_unreachable"));
        }
        let line = String::from_utf8_lossy(&buf);
        let upper = line.to_ascii_uppercase();
        if upper.contains("A001") && upper.contains("OK") {
            break;
        }
        if upper.contains("A001") && (upper.contains("NO") || upper.contains("BAD")) {
            return Err(AppError::new("mail.box_refused"));
        }
    }
    let tcp = reader.into_inner();
    tls_connector()?
        .connect(server_name(host)?, tcp)
        .await
        .map_err(down)
}

enum KeySource {
    MessageId,
    Uid,
    DateAndSize,
}

/// One message as the read's list names it: its number in the folder, the
/// size the server says it has, and what it is remembered by.
struct Listed {
    source: KeySource,
    number: u32,
    size: Option<u32>,
    key: String,
}

/// Sign in, list the newest messages by size and `Message-ID` only, then
/// fetch the ones not read yet one at a time, each landed before the next is
/// fetched.
async fn pull<S>(
    ctx: &Ctx,
    client: async_imap::Client<S>,
    greeting: bool,
    mailbox: &Mailbox,
    sign_in: SignIn<'_>,
    fence: &Fence,
    limits: &ReadLimits,
) -> Result<Fetched>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let account = mailbox.account.as_str();
    let mut session = within(async move {
        let mut client = client;
        if greeting {
            client.read_response().await.map_err(down)?;
        }
        match sign_in {
            SignIn::Password(password) => client
                .login(account, password)
                .await
                .map_err(|(err, _)| refused(err)),
            SignIn::Xoauth2(token) => {
                let auth = OauthToken {
                    raw: format!("user={account}\x01auth=Bearer {token}\x01\x01").into_bytes(),
                };
                client
                    .authenticate("XOAUTH2", auth)
                    .await
                    .map_err(|(err, _)| refused(err))
            }
        }
    })
    .await?;
    let selected = within(async { session.select(&mailbox.folder).await.map_err(down) }).await?;
    let mut fetched = Fetched::default();
    if selected.exists > 0 {
        let most = u32::try_from(limits.listed.max(1)).unwrap_or(u32::MAX);
        let first = selected.exists.saturating_sub(most - 1).max(1);
        fence.step(
            limits
                .listed
                .max(1)
                .saturating_mul(LISTED_EACH)
                .saturating_add(TALK),
        );
        let scope = crate::identity::digest_of(&format!(
            "{:?}",
            (
                &mailbox.host,
                mailbox.port,
                &mailbox.account,
                &mailbox.folder,
                selected.uid_validity
            )
        ));
        let listed = within(list(&mut session, first, selected.exists, &scope)).await?;
        let known = already_among(
            ctx.handle(),
            listed.iter().map(|one| one.key.clone()).collect(),
        )
        .await?;
        let closed =
            waiting_for_an_app(ctx, listed.iter().map(|one| one.key.clone()).collect()).await?;
        let mut held = held_among(
            ctx.handle(),
            listed.iter().map(|one| one.key.clone()).collect(),
        )
        .await?;
        let (mut bodies, mut taken) = (0_usize, 0_usize);
        let mut rest = listed.into_iter();
        while let Some(one) = rest.next() {
            if known.contains(&one.key) {
                fetched.skipped += 1;
                continue;
            }
            if held.contains(&one.key) {
                fetched.held += 1;
                continue;
            }
            if closed.contains(&one.key) {
                fetched.waiting += 1;
                continue;
            }
            let size = one.size.map_or(limits.largest, |size| {
                usize::try_from(size).unwrap_or(usize::MAX)
            });
            if size > limits.largest {
                if remember(ctx.handle(), &one.key, None, None, "unreadable").await? {
                    fetched.unmatched += 1;
                } else {
                    fetched.skipped += 1;
                }
                continue;
            }
            if bodies >= limits.messages || taken.saturating_add(size) > limits.bytes {
                fetched.waiting += 1;
                continue;
            }
            bodies += 1;
            fence.step(limits.largest.saturating_add(TALK));
            let body = match within(body_of(&mut session, one.number)).await {
                Ok(body) => body,
                // It said it was small and was not: it is remembered as
                // unreadable, the socket is gone, and the rest waits.
                Err(_) if fence.was_cut() => {
                    remember(ctx.handle(), &one.key, None, None, "unreadable").await?;
                    fetched.unmatched += 1;
                    for after in rest {
                        if known.contains(&after.key) {
                            fetched.skipped += 1;
                        } else if held.contains(&after.key) {
                            fetched.held += 1;
                        } else {
                            fetched.waiting += 1;
                        }
                    }
                    return Ok(fetched);
                }
                Err(err) => return Err(err),
            };
            let Some(body) = body else {
                fetched.unmatched += 1;
                continue;
            };
            taken = taken.saturating_add(body.len());
            let listing = matches!(one.source, KeySource::Uid).then_some(one.key.as_str());
            match land_one(ctx, &body, limits.largest, listing).await? {
                One::Landed => fetched.landed += 1,
                One::Skipped => fetched.skipped += 1,
                One::Unmatched => fetched.unmatched += 1,
                One::Waiting => fetched.waiting += 1,
                One::Held => fetched.held += 1,
                One::Failed => {
                    fetched.failed += 1;
                    if !matches!(one.source, KeySource::DateAndSize) {
                        held.insert(one.key);
                    }
                }
            }
        }
    }
    fence.step(TALK);
    let _ = within(async { session.logout().await.map_err(down) }).await;
    Ok(fetched)
}

/// The messages from `first` to `last`, by number, size and `Message-ID`:
/// never a body.
async fn list<S>(
    session: &mut async_imap::Session<S>,
    first: u32,
    last: u32,
    scope: &str,
) -> Result<Vec<Listed>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let mut items = session
        .fetch(
            format!("{first}:{last}"),
            "(RFC822.SIZE UID INTERNALDATE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])",
        )
        .await
        .map_err(down)?;
    let mut listed = BTreeMap::new();
    while let Some(item) = items.next().await {
        let item = item.map_err(down)?;
        // A server may tell of other messages unasked: their flags.
        if !(first..=last).contains(&item.message) || item.size.is_none() {
            continue;
        }
        let key = item
            .header()
            .and_then(|header| mail_parser::MessageParser::default().parse_headers(header))
            .and_then(|header| clean_id(&header));
        // Sequence numbers can be reassigned after an expunge. Without a
        // UID only the digest of the fetched body identifies the letter.
        let (key, source) = match (key, item.uid) {
            (Some(id), _) => (id, KeySource::MessageId),
            (None, Some(uid)) => (format!("listed-{scope}-{uid}"), KeySource::Uid),
            (None, None) => (
                format!(
                    "listed-{}-{}",
                    item.internal_date()
                        .map(|date| date.to_rfc3339())
                        .unwrap_or_default(),
                    item.size.unwrap_or(0)
                ),
                KeySource::DateAndSize,
            ),
        };
        listed.entry(item.message).or_insert(Listed {
            source,
            number: item.message,
            size: item.size,
            key,
        });
    }
    Ok(listed.into_values().collect())
}

/// One message, whole.
async fn body_of<S>(session: &mut async_imap::Session<S>, number: u32) -> Result<Option<Vec<u8>>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let mut items = session
        .fetch(number.to_string(), "BODY.PEEK[]")
        .await
        .map_err(down)?;
    let mut body = None;
    while let Some(item) = items.next().await {
        let item = item.map_err(down)?;
        if item.message == number && body.is_none() {
            body = item.body().map(<[u8]>::to_vec);
        }
    }
    Ok(body)
}
