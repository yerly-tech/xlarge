use chrono::NaiveDate;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{
    Change, DirectoryEntry, Employee, Filter, Headed, Leaving, Linking, NamingHead, NewEmployee,
    Rehiring, Unlinked,
};

use super::*;

// ─────────────────────────────── cards ───────────────────────────────

/// A day as a person means it: parsed, so 31 February is refused here with a
/// code that says so, and written back zero-padded, so `2026-1-5` is stored as
/// the day the schema's shape expects.
pub(crate) fn day(text: &str, field: &str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("employees.not_a_day").on_field(field))
}

fn optional_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    tidy(text).map(|text| day(&text, field)).transpose()
}

/// A department code, to the id of the row it names, through what departments
/// publishes (contract rule 10).
async fn department_named(handle: &Handle, code: &str) -> Result<String> {
    xlarge_module_departments::published::by_code(handle, code)
        .await?
        .map(|department| department.id)
        .ok_or_else(|| {
            AppError::new("employees.no_such_department")
                .with("code", code)
                .on_field("department")
        })
}

async fn optional_position(handle: &Handle, code: Option<String>) -> Result<Option<String>> {
    match tidy(code) {
        Some(code) => Ok(Some(position_named(handle, &code).await?)),
        None => Ok(None),
    }
}

async fn optional_department(handle: &Handle, code: Option<String>) -> Result<Option<String>> {
    match tidy(code) {
        Some(code) => Ok(Some(department_named(handle, &code).await?)),
        None => Ok(None),
    }
}

/// A new card. Guarded, because naming a manager takes the reporting-line key
/// and two such writes may collide; the loser is run again rather than told
/// "try again".
pub async fn create(handle: &Handle, by: &str, input: NewEmployee) -> Result<Employee> {
    let position = optional_position(handle, input.position).await?;
    let department = optional_department(handle, input.department).await?;
    let hired_at = optional_day(input.hired_at, "hiredAt")?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('employees', $id) SET
                 name = $name,
                 phone = $phone ?? NONE,
                 position = IF ($position ?? NONE) = NONE THEN NONE
                            ELSE type::record('positions', $position) END,
                 department = IF ($department ?? NONE) = NONE THEN NONE
                              ELSE type::record('departments', $department) END,
                 manager = IF ($manager ?? NONE) = NONE THEN NONE
                           ELSE type::record('employees', $manager) END,
                 hired_at = $hired_at ?? NONE,
                 created_by = type::record('app_user', $by)",
        )
        .bind("id", &id)
        .bind("name", input.name)
        .bind("phone", tidy(input.phone))
        .bind("position", position)
        .bind("department", department)
        .bind("manager", tidy(input.manager))
        .bind("hired_at", hired_at)
        .bind("by", by)
        .run()
        .await?;
    get(handle, &id)
        .await
        .map_err(|_| AppError::internal("employees.not_created"))
}

/// One card by id, or `employees.not_found`.
///
/// Every write that names a card reads it first (contract rule 18), so the
/// audit entry has the row as it was.
pub async fn get(handle: &Handle, id: &str) -> Result<Employee> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('employees', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Employee> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("employees.not_found").with("id", id))
}

/// The ids a guarded write touched: the body ends `RETURN VALUE record::id(id)`
/// over the rows its `UPDATE` changed, which is none when the version moved.
pub(crate) async fn touched(committed: xlarge_platform::db::Guarded<'_>) -> Result<bool> {
    let mut committed = committed.run().await?;
    let ids: Vec<String> = committed.answer()?;
    Ok(!ids.is_empty())
}

/// Change what was named, and only what was named (contract rule 17).
///
/// One statement, so the version check and the write it guards are one
/// transaction. There is no field for the account, the leaving day or the
/// archive: each of those is its own act.
pub async fn update(handle: &Handle, change: Change) -> Result<Employee> {
    let position = match change.position.clone() {
        Some(code) => Some(optional_position(handle, code).await?),
        None => None,
    };
    let department = match change.department.clone() {
        Some(code) => Some(optional_department(handle, code).await?),
        None => None,
    };
    let hired_at = match change.hired_at.clone() {
        Some(text) => Some(optional_day(text, "hiredAt")?),
        None => None,
    };
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('employees', $id) SET
                     name = IF $set_name THEN $name ELSE name END,
                     phone = IF $set_phone THEN $phone ?? NONE ELSE phone END,
                     position = IF $set_position THEN
                         (IF ($position ?? NONE) = NONE THEN NONE
                          ELSE type::record('positions', $position) END)
                         ELSE position END,
                     department = IF $set_department THEN
                         (IF ($department ?? NONE) = NONE THEN NONE
                          ELSE type::record('departments', $department) END)
                         ELSE department END,
                     manager = IF $set_manager THEN
                         (IF ($manager ?? NONE) = NONE THEN NONE
                          ELSE type::record('employees', $manager) END)
                         ELSE manager END,
                     hired_at = IF $set_hired_at THEN $hired_at ?? NONE ELSE hired_at END,
                     version = version + 1
                 WHERE version = $version
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &change.id)
            .bind("version", change.version)
            .bind("set_name", change.name.is_some())
            .bind("name", change.name.unwrap_or_default())
            .bind("set_phone", change.phone.is_some())
            .bind("phone", tidy(change.phone.flatten()))
            .bind("set_position", position.is_some())
            .bind("position", position.flatten())
            .bind("set_department", department.is_some())
            .bind("department", department.flatten())
            .bind("set_manager", change.manager.is_some())
            .bind("manager", tidy(change.manager.flatten()))
            .bind("set_hired_at", hired_at.is_some())
            .bind("hired_at", hired_at.flatten()),
    )
    .await?;
    if !wrote {
        return Err(stale_or_gone(handle, &change.id).await);
    }
    get(handle, &change.id).await
}

/// Somebody leaves: the day is written, the card archived, the work phone
/// cleared and the department they headed left without a head, in one write.
/// The account is not touched; it is the platform's to close (contract rule
/// 10). The card screen checks separately whether it is still open.
pub async fn leave(handle: &Handle, leaving: Leaving) -> Result<Employee> {
    let left_at = day(&leaving.left_at, "leftAt")?;
    let reason = crate::contracts::require_reason(handle, leaving.leaving_reason).await?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('employees', $id)
                     SET left_at = $left_at, archived = true, phone = NONE, heads = NONE,
                         leaving_reason = IF ($reason ?? NONE) = NONE THEN NONE
                             ELSE type::record('leaving_reason', $reason) END,
                         version = version + 1
                     WHERE version = $version AND archived = false
                     RETURN VALUE record::id(id)",
            )
            .bind("id", &leaving.id)
            .bind("version", leaving.version)
            .bind("left_at", left_at)
            .bind("reason", reason),
    )
    .await?;
    if !wrote {
        let now = get(handle, &leaving.id).await?;
        if now.archived {
            return Err(AppError::new("employees.already_left")
                .with("id", &leaving.id)
                .on_field("leftAt"));
        }
        return Err(stale(&leaving.id));
    }
    get(handle, &leaving.id).await
}

/// Somebody who left comes back: the same card reopens, the leaving day is
/// cleared and a new hiring day written. The earlier days are in the audit
/// chain's before-image. The phone stays empty until somebody sets it.
///
/// Not before they left: a rehire dated before the leaving day would make the
/// card read as if they had never gone.
pub async fn rehire(handle: &Handle, rehiring: Rehiring) -> Result<Employee> {
    let hired_at = day(&rehiring.hired_at, "hiredAt")?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('employees', $id)
                     SET previous_service = IF left_at = NONE THEN previous_service ELSE
                         array::append(previous_service ?? [], { hired_at: hired_at, left_at: left_at }) END,
                         left_at = NONE, archived = false, hired_at = $hired_at,
                         leaving_reason = NONE, version = version + 1
                     WHERE version = $version AND archived = true
                         AND (left_at = NONE OR left_at <= $hired_at)
                     RETURN VALUE record::id(id)",
            )
            .bind("id", &rehiring.id)
            .bind("version", rehiring.version)
            .bind("hired_at", &hired_at),
    )
    .await?;
    if !wrote {
        let now = get(handle, &rehiring.id).await?;
        if !now.archived {
            return Err(AppError::new("employees.not_left").with("id", &rehiring.id));
        }
        if now.version == rehiring.version
            && now
                .left_at
                .as_deref()
                .is_some_and(|left| left > hired_at.as_str())
        {
            return Err(AppError::new("employees.rehired_before_left")
                .with("left", now.left_at.unwrap_or_default())
                .on_field("hiredAt"));
        }
        return Err(stale(&rehiring.id));
    }
    get(handle, &rehiring.id).await
}

/// The account a card belongs to, set, moved or cleared. The only statement
/// that writes `employees.user`, and only an owner, in person, reaches it.
///
/// Phase 3's laboratory refuses this through a hook of its own once the
/// account has signed results: moving it then would credit old work to
/// somebody else.
pub async fn link_user(handle: &Handle, linking: Linking) -> Result<Employee> {
    let Some(user) = linking.user else {
        return Err(AppError::new("employees.say_which_account").on_field("user"));
    };
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('employees', $id)
                     SET user = IF ($user ?? NONE) = NONE THEN NONE
                                ELSE type::record('app_user', $user) END,
                         version = version + 1
                     WHERE version = $version
                     RETURN VALUE record::id(id)",
            )
            .bind("id", &linking.id)
            .bind("version", linking.version)
            .bind("user", tidy(user)),
    )
    .await
    .map_err(|err| {
        if err.code == "db.duplicate" {
            AppError::new("employees.account_already_linked").on_field("user")
        } else {
            err
        }
    })?;
    if !wrote {
        return Err(stale_or_gone(handle, &linking.id).await);
    }
    get(handle, &linking.id).await
}

/// Who heads a department, by the department's id. Nobody is an empty answer
/// rather than a refusal: a department with no head is a department, and its
/// screen says so (spec 009).
pub async fn head_of(handle: &Handle, department: &str) -> Result<Headed> {
    let mut response = handle
        .conn()
        .query(
            "SELECT $department AS id, record::id(id) AS head, name AS head_name
             FROM employees
             WHERE heads = type::record('departments', $department) LIMIT 1",
        )
        .bind(("department", department.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Headed> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().unwrap_or(Headed {
        id: department.to_string(),
        head: None,
        head_name: None,
    }))
}

/// Name who heads a department, or nobody (spec 009).
///
/// One write moves it: whoever headed the department stops and the person
/// named starts, so the unique index is never met by a person, and both cards'
/// versions move, so somebody correcting either card at the same moment is
/// told it changed. Naming a head is an assignment, like handing a sample
/// over: the last one named is the head, the chain has each, and the screen
/// that names one shows who heads it now.
///
/// A person heads one department at most, and is never moved off another
/// without a word: naming somebody who heads a different one is refused, in
/// the write, so two people naming them at once cannot both pass. Somebody
/// who has left heads nothing, which the schema refuses.
///
/// Answers who heads the department now: the department's own history is
/// where naming its head is written (`SUBJECTS`).
pub async fn name_head(handle: &Handle, naming: NamingHead) -> Result<Headed> {
    let Some(head) = naming.head else {
        return Err(AppError::new("employees.say_who_heads_it").on_field("head"));
    };
    let head = tidy(head);
    let before = head_of(handle, &naming.id).await?;
    if head.is_none() && before.head.is_none() {
        return Err(AppError::new("employees.nobody_heads_it").on_field("head"));
    }
    handle
        .guarded(
            "LET $department = type::record('departments', $id);
             IF $head != NONE {
                 LET $holds = (SELECT VALUE heads FROM type::record('employees', $head))[0];
                 IF $holds != NONE AND $holds != $department {
                     THROW '{\"code\":\"employees.already_heads\",\"field\":\"head\"}'
                 };
             };
             UPDATE employees SET heads = NONE, version = version + 1
                 WHERE heads = $department
                       AND ($head = NONE OR id != type::record('employees', $head));
             IF $head != NONE {
                 UPDATE type::record('employees', $head)
                     SET heads = $department, version = version + 1
                     WHERE heads != $department;
             };",
        )
        .bind("id", &naming.id)
        .bind("head", head)
        .run()
        .await?;
    head_of(handle, &naming.id).await
}

/// The cards, as an owner or a manager sees them, by name.
pub async fn list(handle: &Handle, page: Page, narrowed: &Filter) -> Result<Listing<Employee>> {
    let (filter, binds) = card_filter(&page, narrowed);
    xlarge_platform::page::read(
        handle,
        Source {
            table: "employees",
            fields: FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Employee| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// The two fields a work picker shows. Nothing about an account or why a
/// person is absent travels with the choices.
#[derive(serde::Serialize, serde::Deserialize, SurrealValue)]
pub(super) struct Choice {
    id: String,
    name: String,
}

pub(super) async fn available(
    handle: &Handle,
    page: Page,
    needs_account: bool,
) -> Result<Listing<Choice>> {
    let (mut filter, mut binds) = card_filter(&page, &Filter::default());
    xlarge_platform::published::staff_filter(handle, needs_account, &mut filter, &mut binds)
        .await?;
    xlarge_platform::page::read(
        handle,
        Source {
            table: "employees",
            fields: "record::id(id) AS id, name",
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Choice| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// The directory: everybody in the workspace may read it, and it answers
/// exactly the allow-list (`DirectoryEntry`), never the row.
pub async fn directory(
    handle: &Handle,
    page: Page,
    narrowed: &Filter,
) -> Result<Listing<DirectoryEntry>> {
    let (filter, binds) = card_filter(&page, narrowed);
    xlarge_platform::page::read(
        handle,
        Source {
            table: "employees",
            fields: DIRECTORY_FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &DirectoryEntry| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// Every condition a literal, so the tenant-boundary scan sees everything that
/// reaches the query; the word somebody typed and the ids a screen asked about
/// travel as bound parameters.
///
/// A card's screen lists who reports to that person, and a department's
/// screen who is in it (spec 009): each is the same list, narrowed by the link
/// the card holds, so the directory narrowed to a department shows exactly
/// what the directory shows.
fn card_filter(
    page: &Page,
    narrowed: &Filter,
) -> (Vec<&'static str>, Vec<(&'static str, serde_json::Value)>) {
    let mut filter = Vec::new();
    if !narrowed.include_archived {
        filter.push("archived = false");
    }
    let mut binds = Vec::new();
    if let Some(text) = page.query.as_deref() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
        binds.push(("query", serde_json::Value::String(text.trim().to_string())));
    }
    if let Some(manager) = tidy(narrowed.reports_to.clone()) {
        filter.push("manager = type::record('employees', $reports_to)");
        binds.push(("reports_to", serde_json::Value::String(manager)));
    }
    if let Some(department) = tidy(narrowed.in_department.clone()) {
        filter.push("department = type::record('departments', $in_department)");
        binds.push(("in_department", serde_json::Value::String(department)));
    }
    if let Some(tag) = tidy(narrowed.tag.clone()) {
        let tag = tag.trim_start_matches("employee_tag:").to_string();
        filter.push(
            "id IN (SELECT VALUE employee FROM employee_tag_link WHERE tag = type::record('employee_tag', $tag))",
        );
        binds.push(("tag", serde_json::Value::String(tag)));
    }
    (filter, binds)
}

/// Accounts that can sign in here and have no open card: somebody the
/// workspace cannot yet say who they are at work, or somebody who has left
/// with their account still open (`left`).
///
/// Read through the platform's published account list; this module never
/// reads the account table (contract rule 10).
pub async fn unlinked_accounts(handle: &Handle, page: Page) -> Result<Listing<Unlinked>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(user) FROM employees WHERE user != NONE AND archived = false;
             SELECT VALUE record::id(user) FROM employees WHERE user != NONE AND archived = true;",
        )
        .await
        .map_err(AppError::from)?;
    let open: Vec<String> = response.take(0).map_err(AppError::from)?;
    let left: Vec<String> = response.take(1).map_err(AppError::from)?;
    let accounts =
        xlarge_platform::published::accounts_that_can_sign_in(handle, &page, open).await?;
    Ok(Listing {
        rows: accounts
            .rows
            .into_iter()
            .map(|account| Unlinked {
                left: left.contains(&account.id),
                id: account.id,
                email: account.email,
                label: account.label,
                state: account.state,
            })
            .collect(),
        next_cursor: accounts.next_cursor,
    })
}

/// No row came back from a write that named one row: the card is not there,
/// or somebody else moved its version first. Said apart, because "not there"
/// is not a reason to open it again.
async fn stale_or_gone(handle: &Handle, id: &str) -> AppError {
    match get(handle, id).await {
        Ok(_) => stale(id),
        Err(err) => err,
    }
}

pub(crate) fn stale(id: &str) -> AppError {
    AppError::new("employees.stale")
        .with("id", id)
        .on_field("version")
}
