use super::*;

use super::applicants::labelled;

async fn the_series(handle: &Handle, company_id: &str) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: company::series_key(SERIES, company_id),
            prefix: "ILN-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub async fn opening_row(handle: &Handle, id: &str) -> Result<Opening> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {OPENING_FIELDS} FROM type::record('job_opening', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Opening> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("recruitment.no_such_opening").with("id", id))
}

/// A new opening, open and numbered, for a department and a position of the
/// workspace's where they are named.
pub async fn create_opening(ctx: &Ctx, input: NewOpening) -> Result<OpeningShown> {
    let handle = ctx.handle();
    let title = input.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::new("recruitment.say_the_title").on_field("title"));
    }
    if !(1..=1000).contains(&input.sought) {
        return Err(AppError::new("recruitment.bad_sought").on_field("sought"));
    }
    let department = match tidy(input.department) {
        Some(code) => Some(
            xlarge_module_departments::published::by_code(handle, &code)
                .await?
                .ok_or_else(|| {
                    AppError::not_found("recruitment.no_such_department").on_field("department")
                })?
                .code,
        ),
        None => None,
    };
    let position = match tidy(input.position) {
        Some(code) => Some(
            xlarge_module_employees::published::position(handle, &code)
                .await?
                .ok_or_else(|| {
                    AppError::not_found("recruitment.no_such_position").on_field("position")
                })?
                .code,
        ),
        None => None,
    };
    let company_id = company::write_company(handle, None)?;
    let series_key = company::series_key(SERIES, &company_id);
    the_series(handle, &company_id).await?;
    let period = series::period_now(handle, &series_key, ctx.timezone()).await?;
    let take = series::taking(&series_key, &period, "code")?;
    let id = xlarge_platform::ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('job_opening', $id) SET
                 company = type::record('company', $company), code = $code, title = $title,
                 department = $department ?? NONE, position = $position ?? NONE,
                 sought = $sought, description = $description ?? NONE,
                 alias = string::lowercase(IF $company = 'the' THEN $code
                         ELSE $company + '-' + $code END),
                 created_by = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("company", company_id)
        .bind("title", title)
        .bind("department", department)
        .bind("position", position)
        .bind("sought", input.sought)
        .bind("description", tidy(input.description))
        .bind("me", ctx.actor())
        .run()
        .await?;
    drop(_one_at_a_time);
    crate::mail::publish_alias(ctx, &id).await?;
    opening(ctx, &id, None).await
}

pub async fn opening(ctx: &Ctx, id: &str, cursor: Option<&str>) -> Result<OpeningShown> {
    let handle = ctx.handle();
    let row = opening_row(handle, id).await?;
    let department_name = match &row.department {
        Some(code) => xlarge_module_departments::published::by_code(handle, code)
            .await?
            .map(|department| department.name),
        None => None,
    };
    let alias_address = match row.alias.clone() {
        Some(local) if row.state == "open" => Some(crate::mail::address_for(handle, &local).await?),
        _ => None,
    };
    let (applicants, applicants_cursor) = if may_read_applicants(ctx) {
        page_applicants(handle, &row.id, cursor).await?
    } else {
        (Vec::new(), None)
    };
    Ok(OpeningShown {
        open: row.state == "open",
        closed: row.state == "closed",
        department_name,
        alias_address,
        applicants,
        applicants_cursor,
        row,
    })
}

/// One page of an opening's applicants, oldest first, 500 at a time.
///
/// The cursor is `created_at` and the id together. A send of many applicants
/// in one statement stamps the same `created_at` on each of them, so the id
/// is what makes the order total and lets the next page start after the last
/// one shown.
async fn page_applicants(
    handle: &Handle,
    opening: &str,
    cursor: Option<&str>,
) -> Result<(Vec<ApplicantRow>, Option<String>)> {
    let at = match cursor {
        Some(text) => Some(applicant_cursor(text)?),
        None => None,
    };
    let after = if at.is_some() {
        "AND (created_at > type::datetime($after) OR (created_at = type::datetime($after) AND id > type::record('applicant', $after_id)))"
    } else {
        ""
    };
    let timeout = xlarge_platform::db::read_timeout_clause();
    let _permit = handle.list_rows((APPLICANT_PAGE as u32) + 1).await?;
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut query = reading.conn().query(format!(
        "SELECT {APPLICANT_FIELDS} FROM applicant
             WHERE opening = type::record('job_opening', $id) {READ_AND} {after}
             ORDER BY created_at, id LIMIT $limit {timeout}"
    ));
    query = query
        .bind(("id", opening.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("limit", (APPLICANT_PAGE as i64) + 1));
    if let Some(at) = at {
        query = query
            .bind(("after", at.sort.unwrap_or_default()))
            .bind(("after_id", at.id));
    }
    let mut found = query.await.map_err(AppError::from)?;
    let mut rows: Vec<ApplicantRow> = found.take(0).map_err(AppError::from)?;
    let next = if rows.len() > APPLICANT_PAGE {
        rows.truncate(APPLICANT_PAGE);
        rows.last()
            .map(|row| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()).encode())
    } else {
        None
    };
    Ok((rows.into_iter().map(labelled).collect(), next))
}

fn applicant_cursor(text: &str) -> Result<Cursor> {
    let at = Cursor::decode(text)?;
    let sortable = at.sort.as_deref().is_some_and(|sort| {
        !sort.is_empty() && sort.parse::<chrono::DateTime<chrono::Utc>>().is_ok()
    });
    if at.id.is_empty() || !sortable {
        return Err(AppError::new("page.bad_cursor").on_field("cursor"));
    }
    Ok(at)
}

/// The openings, newest first: by state, searched by number and title.
pub async fn openings(ctx: &Ctx, filter: OpeningFilter) -> Result<Listing<Opening>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "job_opening",
            fields: OPENING_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Opening| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// An opening closed by hand, at the version read, with today's day.
pub async fn close_opening(ctx: &Ctx, at: At) -> Result<OpeningShown> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("recruitment.admin_only"));
    }
    let row = opening_row(ctx.handle(), &at.id).await?;
    company::write_company(ctx.handle(), Some(&row.company))?;
    if row.state != "open" {
        return Err(AppError::new("recruitment.closed_already").on_field("state"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('job_opening', $id)
                 SET state = 'closed', closed_on = $today, version = version + 1
                 WHERE version = $version AND state = 'open' RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &row.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    crate::mail::withdraw_alias(ctx.handle(), &row.id).await?;
    opening(ctx, &row.id, None).await
}
