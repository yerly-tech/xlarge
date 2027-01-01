//! The bell, and the rules that ring it.
//!
//! Two halves. A notification is one thing somebody should be told, written as
//! a code and its parameters so that it becomes words in the language the
//! reader uses. An alert rule is a row that says when to raise one: a query
//! that returns rows, and a code to say about each of them.
//!
//! The rules being rows is the point. The previous system had nineteen blocks
//! of SQL written into its source, so moving a threshold from thirty days to
//! forty-five meant a release, and no customer could add a rule of their own.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::books::LIVE_WAITS;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;

/// How loud a notification is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warning,
    Danger,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Danger => "danger",
        }
    }
}

impl std::str::FromStr for Level {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "info" => Ok(Level::Info),
            "warning" => Ok(Level::Warning),
            "danger" => Ok(Level::Danger),
            other => Err(AppError::new("notify.unknown_level").with("level", other)),
        }
    }
}

/// Who a notification is for.
#[derive(Debug, Clone)]
pub enum To {
    /// One person, by id.
    Person(String),
    /// Everybody holding a role.
    Role(Role),
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub id: String,
    pub user: Option<String>,
    pub role: Option<String>,
    pub code: String,
    pub params: Option<serde_json::Value>,
    pub level: String,
    pub link: Option<String>,
    pub rule: Option<String>,
    pub about: Option<String>,
    /// The account whose act it reports, when a person's act raised it rather
    /// than a rule the clock runs (spec 075).
    pub sender: Option<String>,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

const FIELDS: &str = "record::id(id) AS id, user, role, code, params, level, link, rule, about, \
                      sender, created_at, read_at";

/// What to tell somebody.
#[derive(Debug, Clone)]
pub struct Message<'a> {
    pub to: To,
    pub code: &'a str,
    pub params: Option<serde_json::Value>,
    pub level: Level,
    /// A screen name, so the bell can take somebody somewhere.
    pub link: Option<String>,
    /// The rule that raised it, and the thing it is about. Together they make
    /// the same alert about the same thing arrive once rather than every time
    /// the rules are run.
    pub rule: Option<String>,
    pub about: Option<String>,
    /// Who did what it says, by account: a person's act, listed in their
    /// Messages as well as on the bell (spec 075).
    pub sender: Option<String>,
    /// The company it is about, by id. One to a role is then read by those of
    /// that role who are in the company, or by the owner where it has none of
    /// them; with no company named, by everybody in the role.
    pub company: Option<String>,
}

impl<'a> Message<'a> {
    pub fn to(to: To, code: &'a str) -> Self {
        Self {
            to,
            code,
            params: None,
            level: Level::Info,
            link: None,
            rule: None,
            about: None,
            sender: None,
            company: None,
        }
    }

    /// What it says is one company's: that of the record it is about.
    pub fn in_company(mut self, company: impl Into<String>) -> Self {
        self.company = Some(company.into());
        self
    }

    pub fn at(mut self, level: Level) -> Self {
        self.level = level;
        self
    }

    pub fn with(mut self, params: serde_json::Value) -> Self {
        self.params = Some(params);
        self
    }

    pub fn pointing_at(mut self, screen: impl Into<String>) -> Self {
        self.link = Some(screen.into());
        self
    }

    pub fn sent_by(mut self, account: impl Into<String>) -> Self {
        self.sender = Some(account.into());
        self
    }

    /// What it is about, once: the same rule said about the same thing again
    /// raises nothing (the unique index on both).
    pub fn once_about(mut self, rule: impl Into<String>, about: impl Into<String>) -> Self {
        self.rule = Some(rule.into());
        self.about = Some(about.into());
        self
    }
}

/// True for a notice to a role in a company where nobody holds the role, or one
/// above it: it is the owner's then, wherever they are, so that somebody hears.
/// A workspace with one company keeps no membership and asks nothing.
const NOBODY_READS: &str = "$role != NONE AND $company != NONE \
     AND array::len(SELECT VALUE id FROM company LIMIT 2) > 1 \
     AND array::len(SELECT VALUE id FROM company_member \
         WHERE company = type::record('company', $company) \
         AND user.role IN $readers AND user.state = 'active' LIMIT 1) = 0";

/// The roles to raise one thing for, of those it is told to: each that somebody
/// of the company reads, and of the rest the first alone. What nobody of the
/// company reads is the owner's (`raise`), who hears of it once, not once a
/// role. A workspace with one company keeps no membership: every role is told.
pub async fn roles_to_tell(handle: &Handle, company: &str, roles: &[Role]) -> Result<Vec<Role>> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::len(SELECT VALUE id FROM company LIMIT 2) > 1;
             RETURN array::distinct(SELECT VALUE user.role FROM company_member
                 WHERE company = type::record('company', $company)
                   AND user.state = 'active')",
        )
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let several: Option<bool> = response.take(0).map_err(AppError::from)?;
    if several != Some(true) {
        return Ok(roles.to_vec());
    }
    // Asked for as a list: a company whose people all have one role answers
    // with a list of one.
    let held: Vec<String> = response.take(1).map_err(AppError::from)?;
    let held: Vec<Role> = held.iter().filter_map(|role| role.parse().ok()).collect();
    let mut to_the_owner = false;
    Ok(roles
        .iter()
        .copied()
        .filter(|role| {
            held.iter().any(|reader| reader.stands_for(*role))
                || !std::mem::replace(&mut to_the_owner, true)
        })
        .collect())
}

/// Which items are still outstanding when the notice is written.
pub enum ListSource {
    /// The caller supplies displayable keys directly.
    Keys,
    /// Recheck the producer's waits in the same transaction.
    PostingWait,
}

/// A personal notice about an ordered list. The rule is scoped to the
/// company and reader. Reading the notice never settles any of its items.
pub struct ItemList {
    pub source: ListSource,
    pub rule: &'static str,
    pub code: &'static str,
    pub more_code: &'static str,
    pub link: &'static str,
    pub level: Level,
}

impl ItemList {
    /// Each eligible member gets an independent receipt. When there are
    /// none, tell the active workspace owners, even outside this company.
    pub async fn tell_roles(
        &self,
        handle: &Handle,
        company: &str,
        roles: &[Role],
        items: &[&str],
    ) -> Result<()> {
        let roles: Vec<_> = roles.iter().map(|role| role.as_str()).collect();
        let mut response = handle.conn().query(
            "LET $members = (SELECT VALUE record::id(id) FROM app_user
                WHERE state='active' AND role IN $roles AND fn::in_company(id, type::record('company',$company)));
             RETURN IF array::len($members) > 0 THEN $members ELSE
                (SELECT VALUE record::id(id) FROM app_user WHERE state='active' AND role='owner') END")
            .bind(("company",company.to_owned())).bind(("roles",roles)).await?;
        let readers: Vec<String> = response.take(1)?;
        // An owner who was covering a vacancy can hand it back.
        handle
            .conn()
            .query(
                "DELETE notification WHERE company=$company AND code IN $codes
            AND rule != NONE AND user NOT IN $readers",
            )
            .bind(("company", company.to_owned()))
            .bind(("codes", vec![self.code, self.more_code]))
            .bind(("readers", readers.clone()))
            .await?
            .check()?;
        for user in readers {
            self.tell(handle, company, &user, items).await?;
        }
        Ok(())
    }

    /// Recheck keys and labels because the findings may already have changed.
    /// Only additions ring again. Older workspaces can have several batches
    /// for one reader, so keep keys already named in other batches there.
    pub async fn tell(
        &self,
        handle: &Handle,
        company: &str,
        user: &str,
        items: &[&str],
    ) -> Result<()> {
        let companies = crate::identity::companies_of(handle, user).await?;
        let prefix = if companies.len() == 1 && companies[0] == company {
            String::new()
        } else {
            format!(
                "{} — ",
                crate::identity::company_of(handle, company).await?.name
            )
        };
        let rule = format!("{}:{company}:{user}", self.rule);
        let mut response = handle
            .conn()
            .query(
                "SELECT params.active AS active, created_at FROM notification
            WHERE company=$company AND user=$user AND rule=$rule ORDER BY created_at",
            )
            .bind(("company", company.to_owned()))
            .bind(("user", user.to_owned()))
            .bind(("rule", rule.clone()))
            .await?;
        #[derive(SurrealValue)]
        struct Batch {
            active: Vec<String>,
        }
        let batches: Vec<Batch> = response.take(0)?;
        let mut batches = batches.iter();
        let current = batches.next();
        let others: std::collections::BTreeSet<_> = batches
            .flat_map(|b| &b.active)
            .map(String::as_str)
            .collect();
        let keys: Vec<_> = items
            .iter()
            .copied()
            .filter(|key| !others.contains(key))
            .collect();
        let old = current.map(|b| b.active.as_slice()).unwrap_or_default();
        if keys.is_empty() && current.is_none() {
            return Ok(());
        }
        // A settlement also edits the receipt. Check its previous keys before
        // replacing it, and decide whether to ring using only live additions.
        let result = handle
            .guarded(format!(
                "LET $live = IF $waits {{ ({LIVE_WAITS}) }} ELSE {{
                     array::map($keys, |$key| {{ document: $key, label: $key }})
                 }};
                 LET $active = $live.document;
                 LET $count = array::len($active);
                 LET $fresh = array::any($active, |$key| $key NOT IN $old);
                 LET $params = {{active: $active, prefix: $prefix,
                     items: string::concat($prefix, array::join(array::slice($live.label, 0, 10), ', ')),
                     more: IF $count > 10 THEN $count - 10 ELSE 0 END}};
                 LET $code = IF $count > 10 THEN $more_code ELSE $single_code END;
                 LET $written = IF $existing {{
                     UPDATE notification SET params=$params, code=$code, about=$active[0],
                         rule=IF $count = 0 THEN NONE ELSE $rule END,
                         read_at=IF $count = 0 THEN read_at ?? time::now() ELSE IF $fresh THEN NONE ELSE read_at END
                     WHERE company=$company AND user=$user AND rule=$rule AND params.active=$old
                         AND ($count = 0 OR params != $params)
                     RETURN {FIELDS}
                 }} ELSE IF $count > 0 {{
                     CREATE notification SET id=type::record('notification', $id),
                         company=$company, user=$user, rule=$rule, code=$code,
                         about=$active[0], params=$params, level=$level, link=$link RETURN {FIELDS}
                 }} ELSE {{ [] }};
                 RETURN IF $fresh THEN $written ELSE [] END;"
            ))
            .bind("company", company)
            .bind("user", user)
            .bind("rule", rule)
            .bind("old", old)
            .bind("existing", current.is_some())
            .bind("waits", matches!(self.source, ListSource::PostingWait))
            .bind("keys", keys)
            .bind("prefix", prefix)
            .bind("more_code", self.more_code)
            .bind("single_code", self.code)
            .bind("level", self.level.as_str())
            .bind("link", self.link)
            .bind("id", crate::ids::new_id())
            .run_block()
            .await;
        let written: Vec<Notification> = match result {
            Ok(mut response) => response.answer()?,
            Err(err) if err.code == "db.duplicate" => return Ok(()),
            Err(err) => return Err(err),
        };
        for notice in written {
            push(handle, &notice).await;
        }
        Ok(())
    }

    /// Inside the source record's event, release $item for $company.
    /// The source supplies the ordered labels of the first ten $remaining keys.
    pub(crate) fn settle(&self, labels: &str) -> String {
        let Self {
            code, more_code, ..
        } = self;
        format!("
        FOR $notice IN (SELECT id, params.active AS pending FROM notification
            WHERE company = $company AND code IN ['{code}', '{more_code}']
                AND $item IN params.active) {{
            LET $remaining = array::filter($notice.pending, |$doc| $doc != $item);
            LET $count = array::len($remaining);
            LET $items = ({labels});
            IF $count = 0 OR array::len($items) = 0 {{
                UPDATE $notice.id SET read_at = read_at ?? time::now(), rule = NONE, params.active = [];
            }} ELSE {{
                UPDATE $notice.id SET params.active = $remaining, about = $remaining[0],
                    params.items = string::concat(params.prefix ?? '', array::join($items, ', ')),
                    params.more = IF $count > 10 THEN $count - 10 ELSE 0 END,
                    code = IF $count > 10 THEN '{more_code}' ELSE '{code}' END;
            }};
        }};")
    }
}

async fn push(handle: &Handle, notice: &Notification) {
    if let Err(err) = crate::web_push::deliver(handle, notice).await {
        tracing::warn!(code = %err.code, "a notice was not pushed");
    }
}

/// Raise one notification. Returns nothing when the same rule has already said
/// the same thing about the same record, which is what keeps a bell useful.
pub async fn raise(handle: &Handle, message: Message<'_>) -> Result<Option<Notification>> {
    let (user, role) = match &message.to {
        To::Person(id) => (Some(id.clone()), None),
        To::Role(role) => (None, Some(role.as_str().to_string())),
    };
    let readers: Vec<&str> = match &message.to {
        To::Person(_) => Vec::new(),
        To::Role(role) => Role::ALL
            .into_iter()
            .filter(|reader| reader.stands_for(*role))
            .map(Role::as_str)
            .collect(),
    };

    let response = handle
        .conn()
        .query(format!(
            "LET $unread = {NOBODY_READS};
             CREATE type::record('notification', $id) SET
                 user = $user, role = IF $unread THEN 'owner' ELSE $role END,
                 code = $code, params = $params,
                 level = $level, link = $link, rule = $rule, about = $about,
                 sender = $sender, company = IF $unread THEN NONE ELSE $company END
             RETURN {FIELDS}"
        ))
        .bind(("id", crate::ids::new_id()))
        .bind(("user", user))
        .bind(("role", role))
        .bind(("code", message.code.to_string()))
        .bind(("params", message.params))
        .bind(("level", message.level.as_str().to_string()))
        .bind(("link", message.link))
        .bind(("rule", message.rule))
        .bind(("about", message.about))
        .bind(("sender", message.sender))
        .bind(("company", message.company))
        .bind(("readers", readers))
        .await;

    // A unique index refuses at execution, not at read time, so the refusal
    // can arrive at either edge: when the statement is sent, or when its result
    // is taken. Both are the same fact, and both mean the same thing here.
    let taken: Result<Option<Notification>> = match response {
        Ok(mut response) => response.take(1).map_err(AppError::from),
        Err(err) => Err(AppError::from(err)),
    };
    match taken {
        Ok(Some(notice)) => {
            // A browser that asked to be told is told once, here, because this
            // is the one place a notice is born. No subscription means no call
            // (spec 178, B47). A push that fails does not unwrite the bell.
            // The network is asked only when a browser is subscribed. Asking
            // before that would claim this process's egress and stop a test
            // that still has to stand one in (spec 178, B47).
            push(handle, &notice).await;
            Ok(Some(notice))
        }
        Ok(None) => Ok(None),
        // The index on (rule, about) refused it: this alert has already been
        // raised about this thing, and nobody needs a bell that repeats itself.
        Err(err) if err.code == "db.duplicate" => Ok(None),
        Err(err) => Err(err),
    }
}

/// The notices this person reads: their own, and their role's where the notice
/// is about no company or about one of this request's. Bind `company::bound`
/// beside `$user` and `$roles`.
const THEIRS: &str = "(user = $user OR (role IN $roles \
     AND (company = NONE OR $xl_open = true OR company IN $xl_companies)))";

/// [`THEIRS`] of those not read yet.
const THEIRS_UNREAD: &str = "read_at IS NONE AND (user = $user OR (role IN $roles \
     AND (company = NONE OR $xl_open = true OR company IN $xl_companies)))";

/// What one person has not read yet: theirs, and their role's.
/// A page of what this person has not read yet, newest first.
pub async fn unread_page(
    handle: &Handle,
    user_id: &str,
    role: Role,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Notification>> {
    let mut binds = vec![
        ("user", serde_json::Value::String(user_id.to_string())),
        ("roles", roles_of(role)),
    ];
    crate::company::extend_binds(handle, &mut binds);
    crate::page::read_editor(
        handle,
        crate::page::Source {
            table: "notification",
            fields: FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &[THEIRS_UNREAD],
        },
        page,
        binds,
        |notice: &Notification| crate::page::Cursor::by_id(notice.id.clone()),
    )
    .await
}

/// A page of everything this person has been told, read or not, newest first
/// (spec 008): the notifications page, where the bell keeps only what is new.
pub async fn all_page(
    handle: &Handle,
    user_id: &str,
    role: Role,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Notification>> {
    let mut binds = vec![
        ("user", serde_json::Value::String(user_id.to_string())),
        ("roles", roles_of(role)),
    ];
    crate::company::extend_binds(handle, &mut binds);
    crate::page::read_editor(
        handle,
        crate::page::Source {
            table: "notification",
            fields: FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &[THEIRS],
        },
        page,
        binds,
        |notice: &Notification| crate::page::Cursor::by_id(notice.id.clone()),
    )
    .await
}

/// One line of a person's Messages (spec 075): a notice another person's act
/// raised for them alone, with that person's name as it is now.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub id: String,
    pub code: String,
    pub params: Option<serde_json::Value>,
    pub level: String,
    pub link: Option<String>,
    /// Who sent it, as one thing: an agent shown answers masked sees neither
    /// the account nor the name (A28), by the one personal name `sender`.
    pub sender: SentBy,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct SentBy {
    pub id: String,
    pub name: Option<String>,
}

/// A page of what other people sent this person, newest first: their own
/// notices that carry a sender, never a role's, never a rule's (spec 075).
/// The same rows the bell shows, so one opened in either is read in both.
pub async fn messages_page(
    handle: &Handle,
    user_id: &str,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Sent>> {
    crate::page::read(
        handle,
        crate::page::Source {
            table: "notification",
            fields: "record::id(id) AS id, code, params, level, link, \
                     { id: sender, name: type::record('app_user', sender).name } AS sender, \
                     created_at, read_at",
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            // A message from one person to another is its conversation's
            // line in the Messages tab (spec 077), not a second line beside it.
            filter: &["user = $user AND sender IS NOT NONE \
                       AND (link IS NONE OR !string::starts_with(link, 'chat:'))"],
        },
        page,
        vec![("user", serde_json::Value::String(user_id.to_string()))],
        |sent: &Sent| crate::page::Cursor::by_id(sent.id.clone()),
    )
    .await
}

/// Mark everything this person has not read yet as read, and say how many
/// that was (rule 170). Pressed again it finds nothing unread, marks nothing
/// and changes nothing: a read notice keeps the moment it was first read.
///
/// A notice to a role is one row everybody holding the role reads, so two of
/// them marking at the same moment write the same row, and one is refused by
/// the store; it runs again and finds that notice read (`just rehearse
/// crowd`: eight of the staff at once, refused on every run before). So do
/// `open` and `mark_read`.
pub async fn mark_all_read(handle: &Handle, user_id: &str, role: Role) -> Result<usize> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .guarded(format!(
            "UPDATE notification SET read_at = time::now()
             WHERE {THEIRS_UNREAD}
             RETURN VALUE record::id(id)"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("user", user_id)
        .bind("roles", roles_of(role))
        .run()
        .await?;
    let marked: Vec<serde_json::Value> = response.take(0)?;
    Ok(marked.len())
}

/// Open one: marked read if it was not, and handed back whole, so whoever
/// opened it can be taken where it points. Another person's is not found,
/// exactly as `mark_read` answers.
pub async fn open(handle: &Handle, id: &str, user_id: &str, role: Role) -> Result<Notification> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .guarded(format!(
            "UPDATE type::record('notification', $id) SET read_at = read_at ?? time::now()
             WHERE {THEIRS}
             RETURN {FIELDS}"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", id)
        .bind("user", user_id)
        .bind("roles", roles_of(role))
        .run()
        .await?;
    let opened: Vec<Notification> = response.take(0)?;
    opened
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("notify.not_found").with("id", id))
}

/// The roles whose notices this person reads: their own and those below it,
/// because an owner can act on what a manager is told.
fn roles_of(role: Role) -> serde_json::Value {
    serde_json::Value::Array(
        role.covers()
            .into_iter()
            .map(|role| serde_json::Value::String(role.to_string()))
            .collect(),
    )
}

pub async fn unread(handle: &Handle, user_id: &str, role: Role) -> Result<Vec<Notification>> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM notification
             WHERE {THEIRS_UNREAD}
             ORDER BY created_at DESC LIMIT 100"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("user", user_id.to_string()))
        // Not an exact match: an owner is told what a manager is told, because
        // an owner can act on it. A staff member is told only what is theirs.
        .bind((
            "roles",
            role.covers()
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<String>>(),
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Mark one as read, if it is this person's to read.
///
/// A notification for somebody else, or for a role this person does not stand
/// for, is left alone and the answer is the same as for one that does not
/// exist: nobody learns what somebody else was told by trying ids.
pub async fn mark_read(handle: &Handle, id: &str, user_id: &str, role: Role) -> Result<()> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .guarded(format!(
            "UPDATE type::record('notification', $id) SET read_at = time::now()
             WHERE {THEIRS}
             RETURN record::id(id) AS id"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", id)
        .bind("user", user_id)
        .bind("roles", roles_of(role))
        .run()
        .await?;
    let marked: Vec<serde_json::Value> = response.take(0)?;
    if marked.is_empty() {
        return Err(AppError::not_found("notify.not_found").with("id", id));
    }
    Ok(())
}

/// One connection's bell. The map's key is that connection's address
/// (`Handle::connection_id`). The address is only unique while the `Arc` it
/// points at lives, so the handle is kept here until the bell is removed.
/// Without it, a finished test drops the connection, the allocator reuses the
/// address for another database, and a new listener joins a query that is not
/// on the database it just opened: `INFO FOR TABLE` then counts no live query.
struct Bell {
    told: Arc<tokio::sync::broadcast::Sender<serde_json::Value>>,
    connection: Handle,
}

/// The bells of this process: per connection to a workspace's database, the
/// channel its one live query on notifications is told into (below).
type Bells = std::collections::HashMap<usize, Bell>;
static BELLS: std::sync::LazyLock<std::sync::Mutex<Bells>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Bells::new()));

fn bells() -> std::sync::MutexGuard<'static, Bells> {
    // Every change to the map is one insert or one remove: a panic while it
    // was held left nothing half-written.
    BELLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How many notifications one listener may fall behind before it skips some.
/// A tab that skipped is not wrong for long: the client asks for what is
/// unread whenever the stream opens and whenever the bell is opened.
const BEHIND: usize = 256;

/// A stream of notifications as they are written, for a client that should be
/// told rather than left asking.
///
/// The rows arrive as the database has them, which is not quite the shape the
/// wire uses: a record link is a link, not a string. They are turned into plain
/// data here, and filtered to the person watching, so nothing about anybody
/// else's bell reaches them.
///
/// **One live query per server, however many listen** (spec 032's lesson).
/// A query per listener made every notification as many messages on the
/// connection all of the workspace's requests share, and a burst of them was
/// more than SurrealDB would queue for it: in `just rehearse table` it closed
/// that connection ("a WebSocket whose client stopped reading its
/// notifications", surrealdb 3.3.0) and other people's writes failed with
/// "Connection reset". So the first listener opens the query, a task drains it
/// as it speaks into a channel every listener reads, and when nobody is left
/// the task ends it. A listener that falls `BEHIND` skips what it missed
/// rather than holding anybody up.
///
/// The handle is taken by value because the stream has to outlive whoever
/// opened it.
pub async fn watch(
    handle: Handle,
    user_id: &str,
    role: Role,
) -> Result<impl futures::Stream<Item = serde_json::Value> + Send + use<>> {
    use futures::StreamExt;

    let (open, companies) = crate::company::bound(&handle);
    let key = handle.connection_id();
    let heard = match listening_to(key) {
        Some(heard) => heard,
        None => {
            let _turn = RINGING.lock().await;
            match listening_to(key) {
                Some(heard) => heard,
                None => ring_again_on_conflict(handle, key).await?,
            }
        }
    };

    let user = user_id.to_string();
    let roles: Vec<String> = role.covers().into_iter().map(str::to_string).collect();
    let told = futures::stream::unfold(heard, |mut heard| async move {
        loop {
            match heard.recv().await {
                Ok(value) => return Some((value, heard)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(skipped, "a listener fell behind and skipped some");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Ok(told.filter(move |value| {
        let mine = value.get("user").and_then(|v| v.as_str()) == Some(user.as_str());
        let ours = value
            .get("role")
            .and_then(|v| v.as_str())
            .is_some_and(|role| roles.iter().any(|mine| mine == role))
            && value
                .get("company")
                .and_then(|v| v.as_str())
                .is_none_or(|about| open || companies.iter().any(|mine| mine == about));
        std::future::ready(mine || ours)
    }))
}

/// Listeners already on this connection's bell, joined.
fn listening_to(key: usize) -> Option<tokio::sync::broadcast::Receiver<serde_json::Value>> {
    bells().get(&key).map(|bell| bell.told.subscribe())
}

/// The bell's openings, one at a time in this process: listeners arriving
/// together would each open a query of their own, as thirty followers of one
/// table did (`follow::OPENING`). The first opens; the others wait and join.
static RINGING: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

/// The bell's query opened, and opened again when another server registered
/// its own at the same moment and the catalogue answered with a conflict.
async fn ring_again_on_conflict(
    handle: Handle,
    key: usize,
) -> Result<tokio::sync::broadcast::Receiver<serde_json::Value>> {
    crate::db::again_on_conflict(|| ring(handle.clone(), key)).await
}

/// The first listener on a connection: the live query, in a session of its
/// own, and the task that drains it for as long as anybody listens.
///
/// A session of its own because handles share one, and a live query opened on
/// the shared session would outlive the people listening: the driver's own
/// clean-up when a stream is dropped runs in yet another session, which does
/// not own the query, so every closed bell left a query behind that the
/// database went on answering for ever.
async fn ring(
    handle: Handle,
    key: usize,
) -> Result<tokio::sync::broadcast::Receiver<serde_json::Value>> {
    use futures::StreamExt;

    // The query keeps the workspace from being idle for as long as it runs.
    let busy = handle.stay();
    let session = handle.own_session().await?;
    let mut response = session
        .conn()
        .query("LIVE SELECT * FROM notification")
        .await
        .map_err(AppError::from)?;
    let id: Option<surrealdb::types::Value> = response.take(0).map_err(AppError::from)?;
    let mut stream = response
        .stream::<surrealdb::types::Value>(0)
        .map_err(AppError::from)?;
    let mut listening = Listening {
        session,
        id: Some(id.ok_or_else(|| AppError::internal("notify.not_listening"))?),
    };

    let (told, heard) = tokio::sync::broadcast::channel(BEHIND);
    let told = Arc::new(told);
    // The lock ends before anything is awaited. A guard held across the
    // await makes the stream's future unsendable, and the door then refuses
    // the handler.
    let joined = {
        let mut all = bells();
        if let Some(theirs) = all.get(&key) {
            // Somebody else rang this bell while the query was being opened.
            Some(theirs.told.subscribe())
        } else {
            all.insert(
                key,
                Bell {
                    told: told.clone(),
                    connection: handle,
                },
            );
            None
        }
    };
    if let Some(joined) = joined {
        drop(busy);
        release(std::slice::from_mut(&mut listening), &mut stream).await;
        return Ok(joined);
    }
    tokio::spawn(async move {
        // Held by the task and dropped with it: the query ends when the last
        // listener is gone or the database ends it. The guard is the same
        // lifetime. `closed` is that moment, the same way a followed record
        // ends (`follow.rs`), rather than a look once a second during which
        // the connection's address can already have been given to another
        // database.
        let _busy = busy;
        loop {
            tokio::select! {
                () = told.closed() => {
                    // Nobody left, unless somebody came while the lock was
                    // free: they are kept, and so is the query.
                    let gone = {
                        let mut all = bells();
                        if told.receiver_count() == 0 {
                            // The connection is dropped with the entry, while
                            // the lock is held, so its address cannot be
                            // handed out until the key is gone.
                            if let Some(bell) = all.remove(&key) {
                                drop(bell.connection);
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if gone {
                        release(std::slice::from_mut(&mut listening), &mut stream).await;
                        return;
                    }
                }
                next = stream.next() => match next {
                    // Only new ones. An update is somebody marking theirs
                    // read, which is not news to anybody.
                    Some(Ok(arrived)) if arrived.action == surrealdb::types::Action::Create => {
                        // Nobody listening this instant is not an error.
                        let _ = told.send(arrived.data.into_json_value());
                    }
                    Some(_) => {}
                    None => {
                        if let Some(bell) = bells().remove(&key) {
                            drop(bell.connection);
                        }
                        release(std::slice::from_mut(&mut listening), &mut stream).await;
                        return;
                    }
                },
            }
        }
    });
    Ok(heard)
}

/// One person listening: the session their query lives in, and the query.
/// Following a record (`follow.rs`) holds one of these per query too.
pub(crate) struct Listening {
    pub(crate) session: Handle,
    /// Taken when the query is ended, so dropping the listener does not kill
    /// it a second time.
    pub(crate) id: Option<surrealdb::types::Value>,
}

impl Listening {
    /// End the query on the session that opened it.
    ///
    /// Measured on surrealdb 3.3.4: `response.stream` keeps a fresh session
    /// that never signed in, and dropping the stream makes the driver kill
    /// the query from that session. With authentication on, the kill is
    /// refused and logged (`Anonymous access not allowed`). Killing here,
    /// while this session is still signed in, is what actually ends it.
    pub(crate) async fn end(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let ended = self
            .session
            .conn()
            .query("KILL $id")
            .bind(("id", id))
            .await
            .and_then(|response| response.check());
        if let Err(err) = ended {
            let text = err.to_string();
            // Already gone: the database closed it, or this is the second ask.
            if text.contains("KillStatement") || text.contains("not found") {
                return;
            }
            tracing::warn!(
                kind = err.kind_str(),
                code = %crate::error::map_database_error(&err).code,
                "a live query outlived its listener"
            );
        }
    }
}

/// End every query, then read each stream through to its end.
///
/// The `Killed` notification is what tells the driver the query is already
/// gone, so dropping the stream afterwards does not ask again from a session
/// that never signed in. Without the read, that second kill is the warning
/// the company console logged every few seconds (2026-10-23).
pub(crate) async fn release<S>(listening: &mut [Listening], changes: &mut S)
where
    S: futures::Stream + Unpin,
{
    let drain = async {
        for one in listening.iter_mut() {
            one.end().await;
        }
        use futures::StreamExt;
        while changes.next().await.is_some() {}
    };
    // A stream that never says it ended must not hold the task. Dropping it
    // then may still warn; two seconds is longer than the kill takes.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), drain).await;
}

impl Drop for Listening {
    fn drop(&mut self) {
        // The ordinary end is `release`, which kills and then reads the
        // stream. This is the path that never got there: the task was
        // dropped mid-wait. The session that opened the query is still this
        // one, and it is still signed in.
        let Some(id) = self.id.take() else {
            return;
        };
        let session = self.session.clone();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            let ended = session
                .conn()
                .query("KILL $id")
                .bind(("id", id))
                .await
                .and_then(|response| response.check());
            if let Err(err) = ended {
                let text = err.to_string();
                if text.contains("KillStatement") || text.contains("not found") {
                    return;
                }
                tracing::warn!(
                    kind = err.kind_str(),
                    code = %crate::error::map_database_error(&err).code,
                    "a live query outlived its listener"
                );
            }
        });
    }
}

mod rules;

#[cfg(test)]
use rules::run_rules;
pub use rules::*;

#[cfg(test)]
mod tests;
