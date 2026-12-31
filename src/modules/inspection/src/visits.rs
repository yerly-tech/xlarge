//! Planning an inspection, giving it to an inspector, and doing the checklist
//! (spec 158). The checklist is copied when the inspection starts, not when
//! it is planned, so a template changed after the start leaves this one as
//! it was.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::permission::allows_for;
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    Assigning, At, Cancelling, Changing, Conclusion, Filter, Inspection, InspectionRow, LineRow,
    NewInspection, PhotoRow, ReportRow, Ticking,
};
/// The series an inspection is numbered from: INS-2026-0001.
pub const SERIES: &str = "inspection.job";

const FIELDS: &str = "record::id(id) AS id, code, record::id(partner) AS partner, \
     partner.name AS partner_name, item, site, record::id(region) AS region, \
     region.name AS region_name, record::id(scheme) AS scheme, scheme.name AS scheme_name, \
     record::id(template) AS template, \
     IF inspector = NONE THEN NONE ELSE record::id(inspector) END AS inspector, \
     IF inspector = NONE THEN NONE ELSE inspector.name END AS inspector_name, \
     planned_on, state, conclusion, reason, version";

const LINES: &str = "record::id(id) AS id, position, text, required, verdict, note";

const PHOTOS: &str = "record::id(id) AS id, record::id(line) AS line, line.position AS position, \
     name, checksum, record::id(taken_by) AS taken_by, taken_at";

const REPORTS: &str = crate::reports::REPORT_FIELDS;

pub fn admin(ctx: &Ctx) -> bool {
    allows_for(ctx.principal(), "inspection.admin")
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn day(text: &str) -> Result<String> {
    let text = text.trim();
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(|_| text.to_string())
        .map_err(|_| AppError::new("inspection.bad_day").on_field("plannedOn"))
}

pub async fn row(handle: &Handle, id: &str) -> Result<InspectionRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('inspection', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<InspectionRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("inspection.no_such").on_field("id"))
}

pub async fn inspection(handle: &Handle, id: &str) -> Result<Inspection> {
    let found = row(handle, id).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINES} FROM inspection_line
                 WHERE inspection = type::record('inspection', $id) ORDER BY position;
             SELECT {PHOTOS} FROM inspection_photo
                 WHERE inspection = type::record('inspection', $id) ORDER BY taken_at;
             SELECT {REPORTS} FROM inspection_report
                 WHERE inspection = type::record('inspection', $id) ORDER BY revision;"
        ))
        .bind(("id", found.id.clone()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<LineRow> = response.take(0).map_err(AppError::from)?;
    let photos: Vec<PhotoRow> = response.take(1).map_err(AppError::from)?;
    let reports: Vec<ReportRow> = response.take(2).map_err(AppError::from)?;
    let has_report = reports.iter().any(|report| report.replaced_by.is_none());
    let open = matches!(found.state.as_str(), "planned" | "in_progress");
    let done = found.state == "done";
    Ok(Inspection {
        planned: found.state == "planned",
        in_progress: found.state == "in_progress",
        can_issue: done
            && !has_report
            && found
                .conclusion
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty()),
        open,
        done,
        has_report,
        row: found,
        lines,
        photos,
        reports,
    })
}

pub async fn list(ctx: &Ctx, page: Page, filter: Filter) -> Result<Listing<InspectionRow>> {
    let mut conditions: Vec<&'static str> = vec![
        "id NOT IN (SELECT VALUE inspection FROM inspection_report \
         WHERE (retention_state ?? 'legacy') != 'expired' \
           AND legal_hold_until > type::datetime($now))",
    ];
    let mut binds = page.query_binds();
    binds.push(("now", serde_json::json!(ctx.now().to_rfc3339())));
    if let Some(state) = tidy(filter.state) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(day) = tidy(filter.day) {
        conditions.push("planned_on = $day");
        binds.push(("day", serde_json::json!(day)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(item) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "inspection",
            fields: FIELDS,
            order_by: "planned_on",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &InspectionRow| Cursor::at(row.planned_on.clone(), row.id.clone()),
    )
    .await
}

/// The inspections given to the person reading, for today, where the
/// workspace is.
pub async fn today_s(ctx: &Ctx) -> Result<Vec<InspectionRow>> {
    let Some(me) =
        xlarge_module_employees::published::of_user(ctx.handle(), &ctx.principal().user).await?
    else {
        return Ok(Vec::new());
    };
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM inspection
             WHERE inspector = type::record('employees', $me)
               AND planned_on = $day AND state != 'cancelled'
               AND id NOT IN (SELECT VALUE inspection FROM inspection_report
                   WHERE (retention_state ?? 'legacy') != 'expired'
                     AND legal_hold_until > type::datetime($now))
             ORDER BY code"
        ))
        .bind(("me", me.id))
        .bind(("day", today(ctx)))
        .bind(("now", ctx.now().to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub(crate) async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "INS-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// The person given an inspection, or the one it was taken from, is told.
async fn tell(handle: &Handle, row: &InspectionRow, person: &str, given: bool) {
    let (code, rule) = if given {
        ("inspection.told.given", "inspection.given")
    } else {
        ("inspection.told.taken", "inspection.taken")
    };
    let mut told = Message::to(To::Person(person.to_string()), code)
        .with(serde_json::json!({ "code": row.code, "day": row.planned_on }))
        .pointing_at("screen:inspection.one");
    told.rule = Some(format!("{rule}:{}:{person}:{}", row.id, row.version));
    told.about = Some(row.id.clone());
    if let Err(err) = notify::raise(handle, told).await {
        tracing::warn!(code = %err.code, "an inspector was not told");
    }
}

/// An inspector authorised for this scheme and this region, with an account
/// to be told on. Absent is allowed: the inspection can be planned first.
async fn inspector_for(
    handle: &Handle,
    inspector: Option<String>,
    scheme: &str,
    region: &str,
) -> Result<Option<(String, String)>> {
    let Some(inspector) = tidy(inspector) else {
        return Ok(None);
    };
    let card = xlarge_module_employees::published::card(handle, &inspector)
        .await?
        .filter(|card| !card.archived)
        .ok_or_else(|| AppError::not_found("inspection.no_such_person").on_field("inspector"))?;
    let user = xlarge_module_employees::published::user_of(handle, &card.id)
        .await?
        .ok_or_else(|| AppError::new("inspection.no_account").on_field("inspector"))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM inspection_authorisation
             WHERE employee = type::record('employees', $employee)
               AND scheme = type::record('inspection_scheme', $scheme)
               AND withdrawn = false
               AND type::record('inspection_region', $region) IN regions
             ORDER BY id LIMIT 1",
        )
        .bind(("employee", card.id.clone()))
        .bind(("scheme", scheme.to_string()))
        .bind(("region", region.to_string()))
        .await
        .map_err(AppError::from)?;
    let matched: Vec<String> = response.take(0).map_err(AppError::from)?;
    if matched.is_empty() {
        // Say which refusal it is. The schema says the same, and a direct
        // write is refused there too.
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM inspection_authorisation
                 WHERE employee = type::record('employees', $employee)
                   AND scheme = type::record('inspection_scheme', $scheme)
                   AND withdrawn = false
                 ORDER BY id LIMIT 1",
            )
            .bind(("employee", card.id.clone()))
            .bind(("scheme", scheme.to_string()))
            .await
            .map_err(AppError::from)?;
        let scheme_ok: Vec<String> = response.take(0).map_err(AppError::from)?;
        if scheme_ok.is_empty() {
            return Err(AppError::new("inspection.not_authorised").on_field("inspector"));
        }
        return Err(AppError::new("inspection.outside_region").on_field("region"));
    }
    Ok(Some((card.id, user)))
}

/// Whether this account is the inspector, or a manager.
pub(crate) async fn can_work_on(ctx: &Ctx, row: &InspectionRow) -> Result<bool> {
    if admin(ctx) {
        return Ok(true);
    }
    let Some(inspector) = row.inspector.as_deref() else {
        return Ok(false);
    };
    let user = xlarge_module_employees::published::user_of(ctx.handle(), inspector).await?;
    Ok(user.as_deref() == Some(ctx.principal().user.as_str()))
}

pub async fn may_do(ctx: &Ctx, row: &InspectionRow) -> Result<()> {
    if can_work_on(ctx, row).await? {
        Ok(())
    } else {
        Err(AppError::forbidden("inspection.not_yours"))
    }
}

/// Planned for a customer, an item and a day, numbered from the series.
pub async fn plan(ctx: &Ctx, input: NewInspection) -> Result<Inspection> {
    let handle = ctx.handle();
    let item = input.item.trim();
    if item.is_empty() {
        return Err(AppError::new("inspection.say_item").on_field("item"));
    }
    let planned_on = day(&input.planned_on)?;
    let customer = xlarge_module_partners::published::fiscal_of(handle, &input.partner)
        .await?
        .ok_or_else(|| AppError::not_found("inspection.no_such_customer").on_field("partner"))?;
    let region = region_id(handle, &input.region).await?;
    let scheme = scheme_id(handle, &input.scheme).await?;
    let template = template_id(handle, &input.template).await?;
    if !scheme_active(handle, &scheme).await? {
        return Err(AppError::new("inspection.scheme_put_away").on_field("scheme"));
    }
    if !template_active(handle, &template).await? {
        return Err(AppError::new("inspection.template_put_away").on_field("template"));
    }
    let inspector = inspector_for(handle, input.inspector, &scheme, &region).await?;
    the_series(handle).await?;
    let period = planned_on[..4].to_owned();
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let _hold = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM inspection; SELECT VALUE number FROM inspection_report")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('inspection', $id) SET code = $code,
                 partner = type::record('partner', $partner),
                 item = $item, site = $site ?? NONE,
                 region = type::record('inspection_region', $region),
                 scheme = type::record('inspection_scheme', $scheme),
                 template = type::record('inspection_template', $template),
                 inspector = IF $inspector THEN type::record('employees', $inspector) ELSE NONE END,
                 planned_on = $day;"
        ))
        .bind("id", &id)
        .bind("partner", customer.id)
        .bind("item", item.to_string())
        .bind("site", tidy(input.site))
        .bind("region", region)
        .bind("scheme", scheme)
        .bind("template", template)
        .bind("inspector", inspector.clone().map(|(card, _)| card))
        .bind("day", planned_on)
        .run()
        .await?;
    drop(_hold);
    let made = inspection(handle, &id).await?;
    if let Some((_, user)) = inspector.filter(|(_, user)| user != &ctx.principal().user) {
        tell(handle, &made.row, &user, true).await;
    }
    Ok(made)
}

/// Given to an inspector authorised for the scheme and the region. Both
/// people are told, except the one who made the change.
pub async fn assign(ctx: &Ctx, input: Assigning) -> Result<Inspection> {
    let handle = ctx.handle();
    let before = row(handle, &input.id).await?;
    if !matches!(before.state.as_str(), "planned" | "in_progress") {
        return Err(AppError::new("inspection.not_open").on_field("state"));
    }
    let inspector = inspector_for(
        handle,
        Some(input.inspector),
        &before.scheme,
        &before.region,
    )
    .await?
    .ok_or_else(|| AppError::new("inspection.no_such_person").on_field("inspector"))?;
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('inspection', $id) SET
                 inspector = type::record('employees', $inspector), version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &before.id)
        .bind("version", input.version)
        .bind("inspector", inspector.0.clone())
        .run()
        .await?;
    let made = inspection(handle, &before.id).await?;
    if before.inspector.as_deref() != Some(inspector.0.as_str()) {
        let me = ctx.principal().user.as_str();
        if let Some(old) = before.inspector.as_deref()
            && let Some(user) = xlarge_module_employees::published::user_of(handle, old).await?
            && user != me
        {
            tell(handle, &made.row, &user, false).await;
        }
        if inspector.1 != me {
            tell(handle, &made.row, &inspector.1, true).await;
        }
    }
    Ok(made)
}

pub async fn update(ctx: &Ctx, input: Changing) -> Result<Inspection> {
    let handle = ctx.handle();
    let before = row(handle, &input.id).await?;
    if !matches!(before.state.as_str(), "planned" | "in_progress") {
        return Err(AppError::new("inspection.not_open").on_field("state"));
    }
    if let Some(item) = input.item.as_deref()
        && item.trim().is_empty()
    {
        return Err(AppError::new("inspection.say_item").on_field("item"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('inspection', $id) SET
                 item = $item ?? item,
                 site = IF $set_site THEN $site ?? NONE ELSE site END,
                 version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &before.id)
        .bind("version", input.version)
        .bind("item", input.item.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .bind("set_site", input.site.is_some())
        .bind("site", tidy(input.site))
        .run()
        .await?;
    inspection(handle, &before.id).await
}

pub async fn cancel(ctx: &Ctx, input: Cancelling) -> Result<Inspection> {
    let handle = ctx.handle();
    let before = row(handle, &input.id).await?;
    if !matches!(before.state.as_str(), "planned" | "in_progress") {
        return Err(AppError::new("inspection.not_now").on_field("state"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('inspection', $id) SET
                 state = 'cancelled', reason = $reason ?? reason, version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &before.id)
        .bind("version", input.version)
        .bind("reason", tidy(input.reason))
        .run()
        .await?;
    inspection(handle, &before.id).await
}

/// Started, and the checklist copied as the template is now.
pub async fn start(ctx: &Ctx, at: At) -> Result<Inspection> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    may_do(ctx, &before).await?;
    if before.state != "planned" {
        return Err(AppError::new("inspection.not_now").on_field("state"));
    }
    if !template_active(handle, &before.template).await? {
        return Err(AppError::new("inspection.template_put_away").on_field("template"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('inspection', $id) SET state = 'in_progress',
                 started_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'planned' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };
             FOR $item IN (SELECT position, text, required FROM inspection_template_item
                           WHERE template = type::record('inspection_template', $template)
                           ORDER BY position) {
                 CREATE inspection_line SET inspection = type::record('inspection', $id),
                     position = $item.position, text = $item.text, required = $item.required;
             };",
        )
        .bind("id", &before.id)
        .bind("version", at.version)
        .bind("template", &before.template)
        .run()
        .await?;
    inspection(handle, &before.id).await
}

pub async fn tick(ctx: &Ctx, input: Ticking) -> Result<Inspection> {
    let handle = ctx.handle();
    let found = inspection(handle, &input.id).await?;
    may_do(ctx, &found.row).await?;
    if found.row.state != "in_progress" {
        return Err(AppError::new("inspection.not_open").on_field("state"));
    }
    if !matches!(
        input.verdict.as_str(),
        "in_order" | "not_in_order" | "not_applicable"
    ) {
        return Err(AppError::new("inspection.bad_verdict").on_field("verdict"));
    }
    let line = found
        .lines
        .iter()
        .find(|line| line.position == input.position)
        .ok_or_else(|| AppError::not_found("inspection.no_such_line").on_field("position"))?;
    handle
        .guarded(
            "UPDATE type::record('inspection_line', $line) SET verdict = $verdict,
                 note = $note ?? note, ticked_by = type::record('app_user', $by),
                 ticked_at = time::now();",
        )
        .bind("line", &line.id)
        .bind("verdict", input.verdict.trim())
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    inspection(handle, &found.row.id).await
}

pub async fn complete(ctx: &Ctx, at: At) -> Result<Inspection> {
    let handle = ctx.handle();
    let found = inspection(handle, &at.id).await?;
    may_do(ctx, &found.row).await?;
    if found.row.state != "in_progress" {
        return Err(AppError::new("inspection.not_now").on_field("state"));
    }
    if found.row.version != at.version {
        return Err(AppError::new("inspection.stale").on_field("version"));
    }
    if found
        .lines
        .iter()
        .any(|line| line.required && line.verdict.is_none())
    {
        return Err(AppError::new("inspection.required_left").on_field("state"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('inspection', $id) SET state = 'done',
                 completed_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &found.row.id)
        .bind("version", at.version)
        .run()
        .await?;
    inspection(handle, &found.row.id).await
}

pub async fn conclude(ctx: &Ctx, input: Conclusion) -> Result<Inspection> {
    let handle = ctx.handle();
    let found = inspection(handle, &input.id).await?;
    may_do(ctx, &found.row).await?;
    if found.has_report {
        return Err(AppError::new("inspection.issued").on_field("conclusion"));
    }
    if !matches!(found.row.state.as_str(), "planned" | "in_progress" | "done") {
        return Err(AppError::new("inspection.not_open").on_field("state"));
    }
    let conclusion = input.conclusion.trim();
    if conclusion.is_empty() {
        return Err(AppError::new("inspection.no_conclusion").on_field("conclusion"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('inspection', $id) SET
                 conclusion = $conclusion, version = version + 1
             WHERE version = $version AND state != 'cancelled' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &found.row.id)
        .bind("version", input.version)
        .bind("conclusion", conclusion.to_string())
        .run()
        .await?;
    inspection(handle, &found.row.id).await
}

async fn region_id(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('inspection_region', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("inspection.no_such_region").on_field("id"))
}

async fn scheme_id(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('inspection_scheme', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("inspection.no_such_scheme").on_field("id"))
}

async fn template_id(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('inspection_template', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("inspection.no_such_template").on_field("id"))
}

async fn scheme_active(handle: &Handle, id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE active FROM type::record('inspection_scheme', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(false))
}

async fn template_active(handle: &Handle, id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE active FROM type::record('inspection_template', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(false))
}
