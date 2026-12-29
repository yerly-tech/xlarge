use super::opening::retrying_on_conflict;
use super::users::get_by_id;
use super::*;

/// The id of the one company every workspace starts with (spec 189). A
/// workspace that never makes a second company keeps this row and its records
/// stay where they were.
pub const DEFAULT_COMPANY: &str = "the";

/// A company in a workspace (spec 189): what it is called, and what the tax
/// law needs beside the name.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Company {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_office: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The partner that is this company (spec 189). None until one is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner: Option<String>,
    pub version: i64,
}

const COMPANY_FIELDS: &str = "record::id(id) AS id, name, tax_number, tax_office, address, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, version";

/// Give a workspace its one company if it has none (spec 189). Applied with
/// the identity schema, so a workspace that already held records keeps them
/// all under `company:the` and a one-company workspace notices nothing.
/// Idempotent: a workspace that already has a company is left alone.
pub async fn ensure_default_company(handle: &Handle) -> Result<()> {
    // Two migrates can both see no company and both create `company:the`.
    // The second is `db.conflict`. The statement is the same the second time,
    // so trying again finds the row and writes nothing (spec 189).
    let name = handle.tenant_key().to_string();
    crate::db::again_on_conflict_for(crate::db::SCHEMA_RETRY_FOR, || {
        let name = name.clone();
        async move {
            handle
                .conn()
                .query(
                    "IF count(SELECT id FROM company) = 0 {
                         CREATE type::record('company', $id) SET name = $name
                     }",
                )
                .bind(("id", DEFAULT_COMPANY))
                .bind(("name", name))
                .await
                .and_then(|response| response.check())
                .map(|_| ())
                .map_err(AppError::from)
        }
    })
    .await
}

/// Name `company:the` after the workspace, when the row still carries a
/// placeholder (spec 189).
///
/// The placeholder is the word `Company`, from a workspace brought forward
/// before this, or the workspace's key, which is all a migration knows. A
/// name anybody chose is left as they wrote it. A workspace with no identity
/// schema yet, or no name of its own, is left alone: signing in must not
/// wait on a company row that is not there.
pub async fn use_workspace_name(handle: &Handle, workspace_name: &str) -> Result<()> {
    let wanted = workspace_name.trim();
    if wanted.is_empty() {
        return Ok(());
    }
    // Companies arrived with identity schema 89. An older database has no
    // company row to name.
    if crate::schema::definitions_version(handle, "identity")
        .await?
        .is_none_or(|version| version < 89)
    {
        return Ok(());
    }
    let Some(name) = default_company_name(handle).await? else {
        ensure_default_company(handle).await?;
        let Some(name) = default_company_name(handle).await? else {
            return Ok(());
        };
        return rename_placeholder(handle, &name, wanted).await;
    };
    rename_placeholder(handle, &name, wanted).await
}

/// The name of `company:the`, or none when that row was never written.
async fn default_company_name(handle: &Handle) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT name FROM ONLY type::record('company', $id)")
        .bind(("id", DEFAULT_COMPANY))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let name = row.map(|row| string_at(&row, "name")).unwrap_or_default();
    Ok((!name.is_empty()).then_some(name))
}

/// Write `wanted` over a placeholder name. A name that is neither the old
/// word nor this workspace's key is somebody's, and stays.
async fn rename_placeholder(handle: &Handle, current: &str, wanted: &str) -> Result<()> {
    let placeholder = current == "Company" || current == handle.tenant_key();
    if !placeholder || current == wanted {
        return Ok(());
    }
    handle
        .conn()
        .query(
            "UPDATE type::record('company', $id) SET name = $name
             WHERE name = $old",
        )
        .bind(("id", DEFAULT_COMPANY))
        .bind(("name", wanted.to_string()))
        .bind(("old", current.to_string()))
        .await
        .and_then(|response| response.check())
        .map(|_| ())
        .map_err(AppError::from)
}

/// The identity schema is not on this database yet. Naming a company can wait.
fn schema_not_there(err: &surrealdb::Error) -> bool {
    let text = err.to_string().to_ascii_lowercase();
    text.contains("does not exist") || text.contains("not found")
}

/// Every company of this workspace, by id.
pub async fn companies(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM company ORDER BY id ASC")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The companies a person belongs to (spec 189). A workspace with one company
/// and no membership row answers that one: that is what makes a workspace
/// from before companies work unchanged. A workspace with more than one and
/// no row for this person answers none.
pub async fn companies_of(handle: &Handle, user: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM company_member
             WHERE user = type::record('app_user', $user)
             ORDER BY company ASC",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let member_of: Vec<String> = response.take(0).map_err(AppError::from)?;
    if !member_of.is_empty() {
        return Ok(member_of);
    }
    let all = companies(handle).await?;
    Ok(if all.len() == 1 { all } else { Vec::new() })
}

/// The people of one company, by id. None is everybody: a workspace with one
/// company has no membership to read (`companies_of`).
pub async fn people_of_company(handle: &Handle, company: &str) -> Result<Option<Vec<String>>> {
    if companies(handle).await?.len() <= 1 {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(user) FROM company_member
             WHERE company = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    Ok(Some(response.take(0).map_err(AppError::from)?))
}

/// Write the companies a person's company session will sign in as (spec 189).
///
/// The id is the person's id. An empty list is a real row: the session
/// signs in and then sees nothing. Called when the request is opened, so a
/// membership added a moment ago is what this request reads.
pub(crate) async fn sync_company_actor(
    handle: &Handle,
    user: &str,
    companies: &[String],
) -> Result<()> {
    // Two requests from the same person open at the same moment, as the shell
    // does after a sign-in, and both write this row. The loser is answered
    // `db.conflict`; it writes the same companies, so trying again is enough.
    retrying_on_conflict(|| {
        handle
            .conn()
            .query(
                "UPSERT type::record('company_actor', $user) SET
                     user = type::record('app_user', $user),
                     companies = array::map($companies, |$company| type::record('company', $company))",
            )
            .bind(("user", user.to_string()))
            .bind(("companies", companies.to_vec()))
            .into_future()
    })
    .await?;
    Ok(())
}

/// The access method `company_read` signs in through. `OVERWRITE`, so a
/// second migrate is the same method.
///
/// The workspace user is `ROLES EDITOR`. An editor applies tables and is
/// refused `DEFINE ACCESS` (surrealdb 3.3.5 answers "Not enough permissions").
/// The server defines the same method when it makes the database, and boot
/// and restore migrate as the server, which is what puts the method back
/// after a takeout. An editor that is refused finds the method already there.
pub(super) async fn define_company_access(handle: &Handle) -> Result<()> {
    crate::db::again_on_conflict_for(crate::db::SCHEMA_RETRY_FOR, || async {
        match handle
            .conn()
            .query(crate::company::access_statement())
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
        {
            Ok(()) => Ok(()),
            Err(err) if err.code == "db.not_permitted" => Ok(()),
            Err(err) => Err(err),
        }
    })
    .await
}

/// Make a person a member of a company (spec 189). Adding them twice changes
/// nothing; a company or a person that does not exist is refused.
pub async fn add_company_member(handle: &Handle, company: &str, user: &str) -> Result<()> {
    company_of(handle, company).await?;
    get_by_id(handle, user).await?;
    handle
        .conn()
        .query(
            "INSERT INTO company_member { company: type::record('company', $company),
                                           user: type::record('app_user', $user) }
             ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(("company", company.to_string()))
        .bind(("user", user.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// One company by id.
pub async fn company_of(handle: &Handle, company: &str) -> Result<Company> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {COMPANY_FIELDS} FROM ONLY type::record('company', $id)"
        ))
        .bind(("id", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Company> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("identity.no_such_company").with("company", company))
}

/// Every company of this workspace with what it keeps of itself, by id: whom a
/// file that names its reader by a tax number may be for (spec 189). Its
/// partner's number is the partner module's to say.
pub async fn every_company(handle: &Handle) -> Result<Vec<Company>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {COMPANY_FIELDS} FROM company ORDER BY id"))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Companies that have no partner yet (spec 189). A database whose companies
/// are not there answers none, so a module can be brought up before them.
pub async fn companies_without_partner(handle: &Handle) -> Result<Vec<(String, String)>> {
    let rows: Vec<serde_json::Value> = match handle
        .conn()
        .query("SELECT record::id(id) AS id, name FROM company WHERE partner = NONE ORDER BY id")
        .await
        .and_then(|mut response| response.take(0))
    {
        Ok(rows) => rows,
        Err(err) if schema_not_there(&err) => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some((
                row.get("id")?.as_str()?.to_string(),
                row.get("name")?.as_str()?.to_string(),
            ))
        })
        .collect())
}

/// The company, other than `except`, whose partner is this one. Several
/// matches take the first id. No companies yet answers none.
pub async fn company_for_partner(
    handle: &Handle,
    partner: &str,
    except: &str,
) -> Result<Option<String>> {
    let found: Vec<String> = match handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM company \
             WHERE partner = type::record('partner', $partner) \
             AND id != type::record('company', $except) \
             ORDER BY id LIMIT 1",
        )
        .bind(("partner", partner.to_string()))
        .bind(("except", except.to_string()))
        .await
        .and_then(|mut response| response.take(0))
    {
        Ok(found) => found,
        Err(err) if schema_not_there(&err) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    Ok(found.into_iter().next())
}

/// Write the partner that is this company, once. A company that already has
/// one is left as it is.
pub async fn set_company_partner(handle: &Handle, company: &str, partner: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('company', $id) SET \
                 partner = type::record('partner', $partner) WHERE partner = NONE",
        )
        .bind(("id", company.to_string()))
        .bind(("partner", partner.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// The company this session is working in (spec 189), or the person's first
/// one when they have not switched. A session that belongs to no company
/// answers none.
pub async fn current_company_of(
    handle: &Handle,
    session: &str,
    user: &str,
) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT IF current_company = NONE THEN NONE
                    ELSE record::id(current_company) END AS company
             FROM ONLY type::record('session', $id)",
        )
        .bind(("id", session.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let company = row
        .map(|row| string_at(&row, "company"))
        .unwrap_or_default();
    if !company.is_empty() {
        return Ok(Some(company));
    }
    Ok(companies_of(handle, user).await?.into_iter().next())
}

/// Work in another company on this session (spec 189). Only a company the
/// person belongs to may be chosen, and a company that does not exist is
/// refused with its own code.
pub async fn set_current_company(
    handle: &Handle,
    session: &str,
    user: &str,
    company: &str,
) -> Result<()> {
    company_of(handle, company).await?;
    if !companies_of(handle, user)
        .await?
        .iter()
        .any(|mine| mine == company)
    {
        return Err(
            AppError::forbidden("identity.not_in_company").with("company", company.to_string())
        );
    }
    handle
        .conn()
        .query("UPDATE ONLY type::record('session', $id) SET current_company = type::record('company', $company)")
        .bind(("id", session.to_string()))
        .bind(("company", company.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// A company id: a letter, then letters, digits and underscores, at most 40.
fn company_id_ok(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && id.len() <= 40
}

/// Add a company and keep the caller in the companies they already see.
///
/// A workspace with one company and no membership rows treats that company
/// as everybody's. The moment a second company exists, a person with no row
/// sees none. So the caller is written as a member of each company they see
/// now, and of the new one. The session stays on the company it was already
/// in, when it had not chosen one yet: otherwise the first membership by id
/// would become the current company on the next request.
pub async fn add_company(
    handle: &Handle,
    session: Option<&str>,
    user: &str,
    seen: &[String],
    current: Option<&str>,
    id: &str,
    name: &str,
) -> Result<Company> {
    let id = id.trim();
    let name = name.trim();
    if !company_id_ok(id) {
        return Err(AppError::new("identity.company_id").on_field("id"));
    }
    if name.is_empty() {
        return Err(AppError::new("identity.company_needs_a_name").on_field("name"));
    }
    match company_of(handle, id).await {
        Ok(_) => {
            return Err(AppError::conflict("identity.company_exists")
                .with("company", id)
                .on_field("id"));
        }
        Err(err) if err.code == "identity.no_such_company" => {}
        Err(err) => return Err(err),
    }
    // The company, the memberships, and where this session stays are one
    // transaction. A crash after the company row used to leave it with nobody
    // in it. A second writer of the same id is `identity.company_exists`,
    // whether the first writer has committed or the insert is ignored.
    let members: Vec<String> = seen
        .iter()
        .filter(|company| company.as_str() != id)
        .cloned()
        .chain(std::iter::once(id.to_string()))
        .collect();
    let stay = current.filter(|text| !text.is_empty()).unwrap_or(id);
    let held = session.filter(|text| !text.is_empty());
    let mut committed = handle
        .guarded(format!(
            "LET $made = (INSERT IGNORE INTO company {{
                 id: type::record('company', $id), name: $name }});
             IF $made = NONE OR array::len($made) = 0 {{
                 THROW '{{\"code\":\"identity.company_exists\",\"field\":\"id\"}}';
             }};
             FOR $company IN $members {{
                 INSERT INTO company_member {{
                     company: type::record('company', $company),
                     user: type::record('app_user', $user)
                 }} ON DUPLICATE KEY UPDATE id = id;
             }};
             IF $place {{
                 UPDATE ONLY type::record('session', $held)
                     SET current_company = type::record('company', $stay);
             }};
             RETURN (SELECT {COMPANY_FIELDS} FROM ONLY type::record('company', $id));"
        ))
        .bind("id", id.to_string())
        .bind("name", name.to_string())
        .bind("members", members)
        .bind("user", user.to_string())
        .bind("place", held.is_some())
        .bind("held", held.unwrap_or("").to_string())
        .bind("stay", stay.to_string())
        .run()
        .await
        .map_err(|err| {
            if err.code == "identity.company_exists" || err.code == "db.duplicate" {
                AppError::conflict("identity.company_exists")
                    .with("company", id)
                    .on_field("id")
            } else {
                err
            }
        })?;
    let row: Option<Company> = committed.answer()?;
    row.ok_or_else(|| AppError::internal("identity.not_updated"))?;
    // The partner is a host port (spec 189), so it cannot join this
    // transaction. Unwired, the books' own migration writes it later.
    crate::company_partner::fill(handle, id).await?;
    company_of(handle, id).await
}
