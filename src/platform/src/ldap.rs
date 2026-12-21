//! Sign in with a directory (spec 178, B53): LDAP or Active Directory.
//!
//! The workspace names the directory and how a person is found: their name
//! written from the address they type, or a search with a service account
//! and then a bind as that person. A group name maps to a role. What is
//! stored of the person is their distinguished name and the lasting id the
//! directory keeps for them, and nothing else. That id, where the directory
//! gives one, opens the account, so an address that moved to somebody else in
//! the directory does not open the first person's account. The
//! service password is sealed, as a mail password is, and no takeout carries
//! it (`door::KEPT_OUT`).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::{self, NewUser, Opened, Role};

const ADMIN: &str = "tenant.admin";
const MOST: usize = 500;

/// How long a directory may take to accept a connection or answer a bind or
/// a search. A sign-in must not wait on a directory that stays quiet.
const DIRECTORY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// One entry a directory returned: its name, and the groups named on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dn: String,
    pub groups: Vec<String>,
    /// The lasting id the directory keeps for the entry (`entryUUID`, or
    /// Active Directory's `objectGUID`), when it gives one.
    pub id: Option<String>,
}

/// What a sign-in asks of a directory. The product's own code binds and
/// searches; a test stands in for the directory and the real one speaks LDAP.
pub trait Directory: Send + Sync {
    /// Bind as `dn` with `password`. `true` when the directory accepts it.
    fn bind(
        &self,
        dn: &str,
        password: &str,
    ) -> impl std::future::Future<Output = Result<bool>> + Send;

    /// Search while bound as `dn` with `password`.
    fn search(
        &self,
        dn: &str,
        password: &str,
        base: &str,
        filter: &str,
    ) -> impl std::future::Future<Output = Result<Vec<Found>>> + Send;
}

/// The directory on the network, through `ldap3` with rustls (spec 178).
/// Tests do not use it: they pass their own [`Directory`].
pub struct LdapDirectory {
    url: String,
    starttls: bool,
}

impl Directory for LdapDirectory {
    async fn bind(&self, dn: &str, password: &str) -> Result<bool> {
        within_the_wait(async {
            let mut ldap = connect(&self.url, self.starttls).await?;
            let result = ldap.simple_bind(dn, password).await.map_err(down)?;
            let _ = ldap.unbind().await;
            Ok(result.success().is_ok())
        })
        .await
    }

    async fn search(
        &self,
        dn: &str,
        password: &str,
        base: &str,
        filter: &str,
    ) -> Result<Vec<Found>> {
        within_the_wait(async {
            let mut ldap = connect(&self.url, self.starttls).await?;
            let bound = ldap.simple_bind(dn, password).await.map_err(down)?;
            if bound.success().is_err() {
                let _ = ldap.unbind().await;
                return Err(AppError::new("auth.ldap_refused"));
            }
            let (entries, _) = ldap
                .search(
                    base,
                    ldap3::Scope::Subtree,
                    filter,
                    vec!["memberOf", "entryUUID", "objectGUID"],
                )
                .await
                .map_err(down)?
                .success()
                .map_err(down)?;
            let found = entries
                .into_iter()
                .map(|entry| {
                    let parsed = ldap3::SearchEntry::construct(entry);
                    let groups = member_of(&parsed);
                    let id = lasting_id(&parsed);
                    Found {
                        dn: parsed.dn,
                        groups,
                        id,
                    }
                })
                .collect();
            let _ = ldap.unbind().await;
            Ok(found)
        })
        .await
    }
}

fn member_of(entry: &ldap3::SearchEntry) -> Vec<String> {
    entry
        .attrs
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("memberof"))
        .map(|(_, values)| values.clone())
        .unwrap_or_default()
}

/// The id a directory keeps for an entry while its name and address change:
/// `entryUUID` (RFC 4530), or Active Directory's `objectGUID`, sixteen bytes
/// written as hex.
fn lasting_id(entry: &ldap3::SearchEntry) -> Option<String> {
    let text = |name: &str| {
        entry
            .attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .and_then(|(_, values)| values.first())
    };
    let uuid = text("entryUUID").map(|uuid| uuid.trim().to_ascii_lowercase());
    let guid = || {
        entry
            .bin_attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("objectGUID"))
            .and_then(|(_, values)| values.first().cloned())
            .or_else(|| text("objectGUID").map(|guid| guid.as_bytes().to_vec()))
            .map(|bytes| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    };
    uuid.filter(|uuid| !uuid.is_empty())
        .or_else(guid)
        .filter(|id: &String| !id.is_empty() && id.len() <= 200)
}

async fn connect(url: &str, starttls: bool) -> Result<ldap3::Ldap> {
    if !a_directory_url(url, starttls) {
        return Err(AppError::new("auth.ldap_bad_url").on_field("url"));
    }
    // rustls is compiled here with two providers, so `ClientConfig::builder`
    // inside ldap3 will not choose. The provider installed is aws-lc-rs. One
    // already chosen is left as it is.
    if url.starts_with("ldaps://") || starttls {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
    let settings = ldap3::LdapConnSettings::new()
        .set_conn_timeout(DIRECTORY_WAIT)
        .set_starttls(starttls);
    let (conn, ldap) = ldap3::LdapConnAsync::with_settings(settings, url)
        .await
        .map_err(down)?;
    ldap3::drive!(conn);
    Ok(ldap)
}

/// Give up when the directory stays quiet past [`DIRECTORY_WAIT`]. The TCP
/// connect timeout does not cover a socket that accepts and then says nothing.
async fn within_the_wait<T: Send>(
    work: impl std::future::Future<Output = Result<T>> + Send,
) -> Result<T> {
    match tokio::time::timeout(DIRECTORY_WAIT, work).await {
        Ok(result) => result,
        Err(_) => Err(down("the directory did not answer")),
    }
}

fn down(err: impl std::fmt::Display) -> AppError {
    tracing::info!(error = %err, "the directory could not be asked");
    AppError::new("auth.ldap_unavailable")
}

/// The person's name, with the address escaped for a DN (RFC 4514).
pub fn person_dn(template: &str, email: &str) -> String {
    template.replace("{email}", ldap3::dn_escape(email).as_ref())
}

/// The search filter, with the address escaped for a filter (RFC 4515).
pub fn person_filter(template: &str, email: &str) -> String {
    template.replace("{email}", ldap3::ldap_escape(email).as_ref())
}

#[derive(Debug, Clone)]
struct Server {
    url: String,
    starttls: bool,
    mode: String,
    base: Option<String>,
    filter: Option<String>,
    bind_dn: Option<String>,
    user_dn: Option<String>,
    version: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ServerRow {
    url: String,
    starttls: Option<bool>,
    mode: String,
    base: Option<String>,
    filter: Option<String>,
    bind_dn: Option<String>,
    user_dn: Option<String>,
    version: i64,
}

struct Person {
    dn: String,
    id: Option<String>,
    groups: Vec<String>,
}

/// Sign in when a directory is connected. `Ok(None)` is not this directory's
/// person (or no directory): the password door still tries. A directory that
/// cannot be asked is an error, not a wrong password.
pub async fn try_sign_in(handle: &Handle, email: &str, password: &str) -> Result<Option<Opened>> {
    let Some(server) = server(handle).await? else {
        return Ok(None);
    };
    let directory = LdapDirectory {
        url: server.url.clone(),
        starttls: server.starttls,
    };
    sign_in_with(handle, &directory, email, password).await
}

/// [`try_sign_in`] against a directory the caller provides. The tests stand
/// in here; the door uses [`try_sign_in`].
pub async fn sign_in_with(
    handle: &Handle,
    directory: &impl Directory,
    email: &str,
    password: &str,
) -> Result<Option<Opened>> {
    tokio::time::timeout(crate::egress::TIME_LIMIT, async {
        let email = email.trim().to_lowercase();
        if email.is_empty() || password.is_empty() || email.len() > 200 || password.len() > MOST {
            return Ok(None);
        }
        let Some(server) = server(handle).await? else {
            return Ok(None);
        };
        let found = match server.mode.as_str() {
            "dn" => by_dn(directory, &server, &email, password).await?,
            "search" => by_search(handle, directory, &server, &email, password).await?,
            _ => return Err(AppError::new("auth.ldap_bad_mode")),
        };
        let Some(person) = found else {
            return Ok(None);
        };
        let role = role_for(handle, &person.groups).await?;
        admit(handle, &email, &person, role).await.map(Some)
    })
    .await
    .map_err(|_| AppError::new("auth.ldap_unavailable"))?
}

async fn by_dn(
    directory: &impl Directory,
    server: &Server,
    email: &str,
    password: &str,
) -> Result<Option<Person>> {
    let template = server
        .user_dn
        .as_deref()
        .filter(|template| template.contains("{email}"))
        .ok_or_else(|| AppError::new("auth.ldap_bad_dn"))?;
    let dn = person_dn(template, email);
    if !directory.bind(&dn, password).await? {
        return Ok(None);
    }
    let (groups, id) = groups_of(directory, &dn, password, server.base.as_deref(), &dn).await?;
    Ok(Some(Person { dn, id, groups }))
}

async fn by_search(
    handle: &Handle,
    directory: &impl Directory,
    server: &Server,
    email: &str,
    password: &str,
) -> Result<Option<Person>> {
    let bind_dn = server
        .bind_dn
        .as_deref()
        .filter(|dn| !dn.is_empty())
        .ok_or_else(|| AppError::new("auth.ldap_bad_dn").on_field("bindDn"))?;
    let base = server
        .base
        .as_deref()
        .filter(|base| !base.is_empty())
        .ok_or_else(|| AppError::new("auth.ldap_bad_base"))?;
    let filter = server
        .filter
        .as_deref()
        .filter(|filter| filter.contains("{email}"))
        .ok_or_else(|| AppError::new("auth.ldap_bad_filter"))?;
    let service = service_password(handle).await?;
    let entries = directory
        .search(bind_dn, &service, base, &person_filter(filter, email))
        .await?;
    // Two people for one address is not a guess.
    if entries.len() != 1 {
        return Ok(None);
    }
    let person = &entries[0];
    if !directory.bind(&person.dn, password).await? {
        return Ok(None);
    }
    let mut groups = person.groups.clone();
    let (named, own_id) = groups_of(directory, bind_dn, &service, Some(base), &person.dn).await?;
    groups.extend(named);
    Ok(Some(Person {
        dn: person.dn.clone(),
        id: person.id.clone().or(own_id),
        groups,
    }))
}

/// Groups named on the person, plus groups that name the person; and the
/// lasting id on the person's own entry.
async fn groups_of(
    directory: &impl Directory,
    bind_dn: &str,
    password: &str,
    base: Option<&str>,
    person: &str,
) -> Result<(Vec<String>, Option<String>)> {
    let mut groups = Vec::new();
    let own = directory
        .search(bind_dn, password, person, "(objectClass=*)")
        .await?;
    let id = own.first().and_then(|entry| entry.id.clone());
    if let Some(entry) = own.first() {
        groups.extend(entry.groups.iter().cloned());
    }
    if let Some(base) = base.filter(|base| !base.is_empty() && *base != person) {
        let escaped = ldap3::ldap_escape(person);
        let filter = format!("(|(member={escaped})(uniqueMember={escaped}))");
        let named = directory.search(bind_dn, password, base, &filter).await?;
        groups.extend(named.into_iter().map(|entry| entry.dn));
    }
    groups.truncate(32);
    Ok((groups, id))
}

async fn role_for(handle: &Handle, groups: &[String]) -> Result<Role> {
    let mapped = groups_mapped(handle).await?;
    Ok(mapped
        .into_iter()
        .filter(|(dn, _)| groups.iter().any(|group| same_dn(group, dn)))
        .map(|(_, role)| role)
        .max_by_key(|role: &Role| role.rank())
        .unwrap_or(Role::Staff))
}

fn same_dn(one: &str, other: &str) -> bool {
    one.trim().eq_ignore_ascii_case(other.trim())
}

/// Open the account the directory's person holds. Their lasting id opens
/// the account linked to it, whatever address they typed; without an id
/// their name does, as before ids were kept. A person the workspace does not
/// know yet is linked once: to the account an owner named for the address,
/// to a new account, or to the account with the address when no other person
/// in the directory holds it and it is not an owner's.
async fn admit(handle: &Handle, email: &str, person: &Person, role: Role) -> Result<Opened> {
    let user = match linked(handle, person).await? {
        Some(user) => {
            remember(handle, &user, person).await?;
            identity::get_by_id(handle, &user).await?
        }
        None => link_once(handle, email, person, role).await?,
    };
    if user.role()? != role {
        // The schema keeps the last owner. A directory that maps them lower
        // still lets them in, as themselves.
        if let Err(err) = identity::set_role(handle, &user.email, role).await
            && err.code != "identity.last_owner"
        {
            return Err(err);
        }
    }
    let user = identity::get_by_id(handle, &user.id).await?;
    identity::sign_in_vouched_for(handle, &user).await
}

/// The account the person is linked to: by their lasting id, or, for a link
/// that has no id yet, by their name.
async fn linked(handle: &Handle, person: &Person) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(user) FROM ldap_person WHERE $uid != NONE AND uid = $uid;
             SELECT VALUE record::id(user) FROM ldap_person WHERE uid = NONE AND dn = $dn;",
        )
        .bind(("uid", person.id.clone()))
        .bind(("dn", person.dn.clone()))
        .await
        .map_err(AppError::from)?;
    let by_id: Vec<String> = response.take(0).map_err(AppError::from)?;
    let by_name: Vec<String> = response.take(1).map_err(AppError::from)?;
    Ok(by_id.into_iter().chain(by_name).next())
}

async fn link_once(
    handle: &Handle,
    email: &str,
    person: &Person,
    role: Role,
) -> Result<identity::User> {
    if let Some(user) = named_by_an_owner(handle, email).await? {
        handle
            .guarded(
                "DELETE ldap_link WHERE address = $address;
                 DELETE ldap_person WHERE user = type::record('app_user', $user);
                 CREATE ldap_person SET user = type::record('app_user', $user),
                     dn = $dn, uid = $uid ?? NONE;",
            )
            .bind("address", email.to_string())
            .bind("user", user.clone())
            .bind("dn", person.dn.clone())
            .bind("uid", person.id.clone())
            .run()
            .await?;
        return identity::get_by_id(handle, &user).await;
    }
    let existing = match identity::get_user(handle, email).await {
        Ok(user) => Some(user),
        Err(err) if err.code == "identity.user_not_found" => None,
        Err(err) => return Err(err),
    };
    let user = match existing {
        Some(user) => {
            if holds_a_link(handle, &user.id).await? {
                // Another person in the directory holds this account: the
                // address moved, or the person is not the one first linked.
                return Err(AppError::forbidden("auth.ldap_taken"));
            }
            if user.role()? == Role::Owner {
                return Err(AppError::forbidden("auth.ldap_owner_unlinked"));
            }
            user
        }
        None => {
            let name = email.split('@').next().unwrap_or(email).to_string();
            identity::create_user(
                handle,
                NewUser {
                    email: email.to_string(),
                    name,
                    role,
                    password: None,
                },
            )
            .await?
        }
    };
    // The unique index on `user` settles two first sign-ins at once.
    handle
        .guarded(
            "CREATE ldap_person SET user = type::record('app_user', $user),
                 dn = $dn, uid = $uid ?? NONE;",
        )
        .bind("user", user.id.clone())
        .bind("dn", person.dn.clone())
        .bind("uid", person.id.clone())
        .run()
        .await?;
    Ok(user)
}

/// Keep the person's name as the directory now gives it, and their id once
/// the directory gives one.
async fn remember(handle: &Handle, user: &str, person: &Person) -> Result<()> {
    handle
        .guarded(
            "UPDATE ldap_person SET dn = $dn, uid = $uid ?? uid
                 WHERE user = type::record('app_user', $user);",
        )
        .bind("user", user.to_string())
        .bind("dn", person.dn.clone())
        .bind("uid", person.id.clone())
        .run()
        .await?;
    Ok(())
}

async fn holds_a_link(handle: &Handle, user: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM ldap_person WHERE user = type::record('app_user', $user)")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

async fn named_by_an_owner(handle: &Handle, email: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(user) FROM ldap_link WHERE address = $address")
        .bind(("address", email.to_string()))
        .await
        .map_err(AppError::from)?;
    let users: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(users.into_iter().next())
}

async fn server(handle: &Handle) -> Result<Option<Server>> {
    let mut response = handle
        .conn()
        .query("SELECT url, starttls, mode, base, filter, bind_dn, user_dn, version FROM ldap_server ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ServerRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| Server {
        url: row.url,
        starttls: row.starttls.unwrap_or(false),
        mode: row.mode,
        base: row.base,
        filter: row.filter,
        bind_dn: row.bind_dn,
        user_dn: row.user_dn,
        version: row.version,
    }))
}

async fn service_password(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT sealed, key_id FROM ldap_secret ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Sealed> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Err(AppError::new("auth.ldap_needs_password"));
    };
    let key = crate::second_step::key().ok_or_else(|| AppError::new("auth.ldap_no_key"))?;
    if key.id() != row.key_id {
        return Err(AppError::new("auth.ldap_unreadable"));
    }
    let bytes = key
        .open(&row.sealed)
        .map_err(|_| AppError::new("auth.ldap_unreadable"))?;
    String::from_utf8(bytes).map_err(|_| AppError::new("auth.ldap_unreadable"))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Sealed {
    sealed: String,
    key_id: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct GroupRow {
    dn: String,
    role: String,
}

async fn groups_mapped(handle: &Handle) -> Result<Vec<(String, Role)>> {
    let mut response = handle
        .conn()
        .query("SELECT dn, role FROM ldap_group")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<GroupRow> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .map(|row| {
            let role = row
                .role
                .parse()
                .map_err(|_| AppError::new("auth.ldap_bad_role"))?;
            Ok((row.dn, role))
        })
        .collect()
}

/// What the owner typed.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub url: String,
    #[serde(default)]
    pub starttls: bool,
    pub mode: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default)]
    pub bind_dn: Option<String>,
    #[serde(default)]
    pub user_dn: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub version: Option<i64>,
}

/// A group and the role it gives.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSetting {
    pub dn: String,
    pub role: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    can_keep_a_password: bool,
    password_kept: bool,
    server: Option<ShownServer>,
    groups: Vec<ShownGroup>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownServer {
    url: String,
    starttls: bool,
    mode: String,
    base: Option<String>,
    filter: Option<String>,
    bind_dn: Option<String>,
    user_dn: Option<String>,
    version: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownGroup {
    dn: String,
    role: String,
}

/// The screen: the directory, whether a password is kept, and the groups.
/// Never the password.
pub async fn shown(handle: &Handle) -> Result<serde_json::Value> {
    let server = server(handle).await?;
    let groups = groups_mapped(handle).await?;
    let kept = secret_is_kept(handle).await?;
    let shown = Shown {
        can_keep_a_password: crate::second_step::key().is_some(),
        password_kept: kept,
        server: server.map(|server| ShownServer {
            url: server.url,
            starttls: server.starttls,
            mode: server.mode,
            base: server.base,
            filter: server.filter,
            bind_dn: server.bind_dn,
            user_dn: server.user_dn,
            version: server.version,
        }),
        groups: groups
            .into_iter()
            .map(|(dn, role)| ShownGroup {
                dn,
                role: role.as_str().to_string(),
            })
            .collect(),
    };
    serde_json::to_value(shown).map_err(|_| AppError::internal("action.bad_output"))
}

async fn secret_is_kept(handle: &Handle) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM ldap_secret ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// Connect the directory, or change it. An empty password keeps the sealed
/// one. The password never comes back on the screen.
pub async fn set(handle: &Handle, asked: Setting) -> Result<serde_json::Value> {
    let url = asked.url.trim().to_string();
    if !a_directory_url(&url, asked.starttls) {
        return Err(AppError::new("auth.ldap_bad_url").on_field("url"));
    }
    let mode = asked.mode.trim().to_ascii_lowercase();
    if mode != "dn" && mode != "search" {
        return Err(AppError::new("auth.ldap_bad_mode").on_field("mode"));
    }
    let base = blank_to_none(asked.base);
    let filter = blank_to_none(asked.filter);
    let bind_dn = blank_to_none(asked.bind_dn);
    let user_dn = blank_to_none(asked.user_dn);
    for text in [&base, &filter, &bind_dn, &user_dn].into_iter().flatten() {
        if text.chars().count() > MOST {
            return Err(AppError::new("auth.ldap_too_long"));
        }
    }
    if mode == "search" {
        if base.is_none() {
            return Err(AppError::new("auth.ldap_bad_base").on_field("base"));
        }
        if filter
            .as_ref()
            .is_none_or(|filter| !filter.contains("{email}"))
        {
            return Err(AppError::new("auth.ldap_bad_filter").on_field("filter"));
        }
        if bind_dn.is_none() {
            return Err(AppError::new("auth.ldap_bad_dn").on_field("bindDn"));
        }
    }
    if mode == "dn" && user_dn.as_ref().is_none_or(|dn| !dn.contains("{email}")) {
        return Err(AppError::new("auth.ldap_bad_dn").on_field("userDn"));
    }
    let previous = server(handle).await?;
    let sealed = seal_password(handle, asked.password.as_deref(), mode == "search").await?;
    let (sealed, key_id) = sealed.unzip();
    let keeps = sealed.is_none() && mode == "search";
    handle
        .guarded(
            "LET $was = type::record('ldap_server', 'the').*;
             IF $was.version != ($version ?? NONE) {
                 THROW '{\"code\":\"auth.ldap_stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('ldap_server', 'the') SET
                 url = $url, starttls = $starttls, mode = $mode,
                 base = $base ?? NONE, filter = $filter ?? NONE,
                 bind_dn = $bind_dn ?? NONE, user_dn = $user_dn ?? NONE,
                 set_at = time::now(), version = ($was.version ?? 0) + 1;
             IF $sealed != NONE AND $sealed != NULL {
                 UPSERT type::record('ldap_secret', 'the') SET
                     sealed = $sealed, key_id = $key_id, set_at = time::now()
             };
             IF $keeps = false AND $mode = 'dn' {
                 DELETE type::record('ldap_secret', 'the')
             };",
        )
        .bind(
            "version",
            asked
                .version
                .or_else(|| previous.as_ref().map(|row| row.version)),
        )
        .bind("url", url)
        .bind("starttls", asked.starttls)
        .bind("mode", mode)
        .bind("base", base)
        .bind("filter", filter)
        .bind("bind_dn", bind_dn)
        .bind("user_dn", user_dn)
        .bind("sealed", sealed)
        .bind("key_id", key_id)
        .bind("keeps", keeps)
        .run()
        .await?;
    shown(handle).await
}

fn a_directory_url(url: &str, starttls: bool) -> bool {
    if url.len() > MOST || url.contains([' ', '@', '?', '#']) {
        return false;
    }
    let rest = if starttls {
        url.strip_prefix("ldap://")
    } else {
        url.strip_prefix("ldaps://")
    };
    rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
}

fn blank_to_none(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

async fn seal_password(
    handle: &Handle,
    password: Option<&str>,
    needed: bool,
) -> Result<Option<(String, String)>> {
    let typed = password
        .map(str::trim)
        .filter(|password| !password.is_empty());
    match typed {
        Some(typed) => {
            if typed.chars().count() > MOST {
                return Err(AppError::new("auth.ldap_too_long").on_field("password"));
            }
            let key = crate::second_step::key()
                .ok_or_else(|| AppError::new("auth.ldap_no_key").on_field("password"))?;
            Ok(Some((key.seal(typed.as_bytes())?, key.id().to_string())))
        }
        None if !needed => Ok(None),
        None => {
            if secret_is_kept(handle).await? {
                Ok(None)
            } else {
                Err(AppError::new("auth.ldap_needs_password").on_field("password"))
            }
        }
    }
}

/// Take the directory away, with its password and its group mappings.
/// The names already stored of people stay until each account is erased.
pub async fn remove(handle: &Handle) -> Result<serde_json::Value> {
    handle
        .guarded(
            "DELETE type::record('ldap_server', 'the');
             DELETE type::record('ldap_secret', 'the');
             DELETE ldap_group;",
        )
        .run()
        .await?;
    shown(handle).await
}

/// Map a group's name to a role. The same name again replaces the role.
pub async fn set_group(handle: &Handle, asked: GroupSetting) -> Result<serde_json::Value> {
    let dn = asked.dn.trim().to_string();
    if dn.is_empty() || dn.chars().count() > MOST {
        return Err(AppError::new("auth.ldap_bad_group").on_field("dn"));
    }
    let role: Role = asked
        .role
        .parse()
        .map_err(|_| AppError::new("auth.ldap_bad_role").on_field("role"))?;
    handle
        .guarded(
            "DELETE ldap_group WHERE string::lowercase(dn) = string::lowercase($dn);
             CREATE ldap_group SET dn = $dn, role = $role;",
        )
        .bind("dn", dn)
        .bind("role", role.as_str().to_string())
        .run()
        .await?;
    shown(handle).await
}

/// Drop one group's mapping.
pub async fn remove_group(handle: &Handle, dn: &str) -> Result<serde_json::Value> {
    let dn = dn.trim();
    if dn.is_empty() {
        return Err(AppError::new("auth.ldap_bad_group").on_field("dn"));
    }
    handle
        .guarded("DELETE ldap_group WHERE string::lowercase(dn) = string::lowercase($dn)")
        .bind("dn", dn.to_string())
        .run()
        .await?;
    shown(handle).await
}

/// An owner's word on an account and the directory.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkSetting {
    pub account: String,
    #[serde(default)]
    pub address: Option<String>,
}

/// An owner's word: the next directory sign-in with `address` (the
/// account's own when none is given) opens `account`. The person in the
/// directory it was linked to no longer opens it. This is how an owner's
/// account is linked, how a taken address is linked by hand, and how a new
/// account is given to a person whose address an older account holds.
pub async fn link(handle: &Handle, asked: LinkSetting) -> Result<serde_json::Value> {
    let user = identity::get_user(handle, &asked.account).await?;
    let address = blank_to_none(asked.address)
        .map(|address| address.to_lowercase())
        .unwrap_or_else(|| user.email.clone());
    if address.len() > 200 || !address.contains('@') {
        return Err(AppError::new("auth.ldap_bad_address").on_field("address"));
    }
    handle
        .guarded(
            "DELETE ldap_link WHERE user = type::record('app_user', $user) OR address = $address;
             DELETE ldap_person WHERE user = type::record('app_user', $user);
             CREATE ldap_link SET user = type::record('app_user', $user), address = $address;",
        )
        .bind("user", user.id)
        .bind("address", address)
        .run()
        .await?;
    shown(handle).await
}

/// The directory screen's actions.
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![
        ActionDef {
            name: "identity.ldap",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The directory people can sign in with, and which groups map to which roles; never the service password",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { shown(ctx.handle()).await }),
        },
        ActionDef {
            name: "identity.set_ldap",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Connect a directory for sign-in, or change it: its address, how a person is found, and the service password",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Setting = crate::wire::read(input)?;
                    set(ctx.handle(), asked).await
                })
            },
        },
        ActionDef {
            name: "identity.remove_ldap",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Disconnect the directory, with its service password and its group mappings",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { remove(ctx.handle()).await }),
        },
        ActionDef {
            name: "identity.set_ldap_group",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Map a directory group to a role, so a person in that group receives it when they sign in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: GroupSetting = crate::wire::read(input)?;
                    set_group(ctx.handle(), asked).await
                })
            },
        },
        ActionDef {
            name: "identity.link_ldap_account",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Let the next directory sign-in with an address open this account: an owner's, one another directory person held, or a new one",
            personal: &["account", "address"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: LinkSetting = crate::wire::read(input)?;
                    link(ctx.handle(), asked).await
                })
            },
        },
        ActionDef {
            name: "identity.remove_ldap_group",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Remove a directory group's role mapping",
            personal: &["dn"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: GroupDn = crate::wire::read(input)?;
                    remove_group(ctx.handle(), &asked.dn).await
                })
            },
        },
    ]
}

#[derive(Debug, Deserialize)]
struct GroupDn {
    dn: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_escaped_in_a_name_and_in_a_filter() {
        let dn = person_dn(
            "uid={email},ou=people,dc=acme,dc=example",
            "a,b@acme.example",
        );
        assert!(dn.contains("\\2c"), "{dn}");
        assert!(!dn.contains("a,b"), "{dn}");
        let filter = person_filter("(mail={email})", "a*b@acme.example");
        assert!(filter.contains("\\2a"), "{filter}");
        assert!(!filter.contains("a*b"), "{filter}");
    }

    #[test]
    fn the_lasting_id_is_entry_uuid_or_the_object_guid_in_hex() {
        let entry = |attrs: Vec<(&str, &str)>, bin: Vec<(&str, Vec<u8>)>| ldap3::SearchEntry {
            dn: "uid=ada,ou=people,dc=acme,dc=example".into(),
            attrs: attrs
                .into_iter()
                .map(|(key, value)| (key.to_string(), vec![value.to_string()]))
                .collect(),
            bin_attrs: bin
                .into_iter()
                .map(|(key, value)| (key.to_string(), vec![value]))
                .collect(),
        };
        let uuid = entry(
            vec![("entryUUID", "0B9A3A5E-8A43-4F3E-9C1D-6F1F0D0A0001")],
            Vec::new(),
        );
        assert_eq!(
            lasting_id(&uuid).as_deref(),
            Some("0b9a3a5e-8a43-4f3e-9c1d-6f1f0d0a0001")
        );
        let guid = entry(
            Vec::new(),
            vec![("objectGUID", vec![0x0b, 0xff, 0x00, 0x7a])],
        );
        assert_eq!(lasting_id(&guid).as_deref(), Some("0bff007a"));
        assert_eq!(
            lasting_id(&entry(vec![("mail", "ada@acme.example")], Vec::new())),
            None
        );
    }

    #[test]
    fn a_directory_address_has_no_password_in_it() {
        assert!(a_directory_url("ldaps://directory.acme.example", false));
        assert!(a_directory_url("ldap://127.0.0.1:389", true));
        assert!(!a_directory_url("ldap://127.0.0.1:389", false));
        assert!(!a_directory_url("ldaps://directory.acme.example", true));
        assert!(!a_directory_url(
            "ldap://user:secret@directory.acme.example",
            true
        ));
        assert!(!a_directory_url("https://directory.acme.example", false));
        assert!(!a_directory_url("ldap://", true));
    }

    /// A directory that accepts the connection and then says nothing must not
    /// hold the sign-in. The bound is the test's: the product's own wait is
    /// shorter, so this fails while connect and bind wait forever.
    #[tokio::test]
    async fn a_silent_directory_is_given_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((sock, _)) = listener.accept().await {
                // Hold the socket open and send nothing back.
                let _held = sock;
                std::future::pending::<()>().await;
            }
        });
        let directory = LdapDirectory {
            url: format!("ldaps://127.0.0.1:{port}"),
            starttls: false,
        };
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            directory.bind("cn=ada,dc=acme,dc=example", "a secret"),
        )
        .await;
        let err = outcome
            .expect("the directory was given up")
            .expect_err("a silent directory is down");
        assert_eq!(err.code, "auth.ldap_unavailable");
    }
}
