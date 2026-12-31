//! Faults (spec 034): anybody signed in says something is broken, and the
//! people who look after the instruments acknowledge it, open or link the
//! work that fixes it, and resolve it.
//!
//! What a fault may do is the schema's (`equipment_fault_*` events); what is
//! here reads the session for the reporter, maps a severity to a request's
//! priority, and writes each step in one guarded statement.

use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Level, Message, To};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::tidy;

use crate::model::{At, ById, Fault, FaultChange, FaultFilter, Linking, NewFault, Resolving};

const FAULT_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, title, description, location, \
     IF equipment = NONE THEN NONE ELSE equipment.code END AS equipment, \
     IF equipment = NONE THEN NONE ELSE equipment.name END AS equipment_name, \
     severity, list_key, stops_use, state, record::id(reporter) AS reporter, \
     IF request = NONE THEN NONE ELSE record::id(request) END AS request, \
     IF request = NONE THEN NONE ELSE request.title END AS request_title, \
     IF request = NONE THEN NONE ELSE request.state END AS request_state, \
     resolved_at, resolution, created_at, version, \
     state != 'resolved' AS open, state = 'reported' AS acknowledgeable, \
     state = 'acknowledged' AS startable, \
     (state != 'resolved' AND equipment != NONE AND request = NONE) AS requestable";

const SEVERITIES: [&str; 4] = ["low", "medium", "high", "critical"];
const STATES: [&str; 4] = ["reported", "acknowledged", "in_progress", "resolved"];

fn severity(given: Option<String>) -> Result<String> {
    match tidy(given) {
        None => Ok("medium".to_string()),
        Some(s) if SEVERITIES.contains(&s.as_str()) => Ok(s),
        Some(s) => Err(AppError::new("equipment.unknown_severity")
            .with("severity", s)
            .on_field("severity")),
    }
}

/// An instrument's id by its code, for a fault: one of this workspace's, in
/// use or not (the schema refuses one put away).
async fn instrument(handle: &Handle, code: &str) -> Result<String> {
    crate::published::by_code(handle, code)
        .await?
        .map(|found| found.id)
        .ok_or_else(|| {
            AppError::new("equipment.no_such_equipment")
                .with("code", code)
                .on_field("equipment")
        })
}

async fn instrument_company(handle: &Handle, code: &str) -> Result<String> {
    crate::published::by_code(handle, code)
        .await?
        .map(|found| found.company)
        .ok_or_else(|| {
            AppError::new("equipment.no_such_equipment")
                .with("code", code)
                .on_field("equipment")
        })
}

/// A fault reported by the person signed in.
pub async fn report(handle: &Handle, reporter: &str, input: NewFault) -> Result<Fault> {
    let source_company = match tidy(input.equipment.clone()) {
        Some(code) => instrument_company(handle, &code).await?,
        None => company::write_company(handle, None)?,
    };
    let company_id = company::write_company(handle, Some(&source_company))?;
    let equipment = match tidy(input.equipment) {
        Some(code) => Some(instrument(handle, &code).await?),
        None => None,
    };
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('equipment_fault', $id) SET
                 company = type::record('company', $company),
                 title = $title, description = $description ?? NONE,
                 location = $location ?? NONE, severity = $severity,
                 stops_use = $stops_use, reporter = type::record('app_user', $reporter),
                 equipment = IF ($equipment ?? NONE) = NONE THEN NONE
                             ELSE type::record('equipment', $equipment) END",
        )
        .bind("id", &id)
        .bind("company", company_id)
        .bind("title", input.title)
        .bind("description", tidy(input.description))
        .bind("location", tidy(input.location))
        .bind("severity", severity(input.severity)?)
        .bind("stops_use", input.stops_use.unwrap_or(false))
        .bind("reporter", reporter)
        .bind("equipment", equipment)
        .run()
        .await?;
    fault(handle, &id)
        .await
        .map_err(|_| AppError::internal("equipment.fault_not_created"))
}

pub async fn fault(handle: &Handle, id: &str) -> Result<Fault> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FAULT_FIELDS} FROM type::record('equipment_fault', $id) WHERE {}",
            READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Fault> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("equipment.fault_not_found").with("id", id))
}

async fn stale_or_gone(handle: &Handle, id: &str) -> AppError {
    match fault(handle, id).await {
        Ok(_) => AppError::new("equipment.stale")
            .with("id", id)
            .on_field("version"),
        Err(err) => err,
    }
}

/// The ids a guarded write touched: its last statement answers them.
async fn touched(committed: xlarge_platform::db::Guarded<'_>) -> Result<bool> {
    let mut committed = committed.run().await?;
    let ids: Vec<String> = committed.answer()?;
    Ok(!ids.is_empty())
}

/// Change what was named on an open fault, and only that (contract rule 17).
pub async fn update(handle: &Handle, change: FaultChange) -> Result<Fault> {
    let held = fault(handle, &change.id).await?;
    company::write_company(handle, Some(&held.company))?;
    let equipment = match change.equipment.clone() {
        Some(Some(code)) => Some(Some(instrument(handle, &code).await?)),
        Some(None) => Some(None),
        None => None,
    };
    let severity = change.severity.map(|s| severity(Some(s))).transpose()?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('equipment_fault', $id) SET
                     title = IF $set_title THEN $title ELSE title END,
                     description = IF $set_description THEN $description ?? NONE
                                   ELSE description END,
                     location = IF $set_location THEN $location ?? NONE ELSE location END,
                     severity = IF $set_severity THEN $severity ELSE severity END,
                     stops_use = IF $set_stops_use THEN $stops_use ELSE stops_use END,
                     equipment = IF $set_equipment THEN
                         (IF ($equipment ?? NONE) = NONE THEN NONE
                          ELSE type::record('equipment', $equipment) END)
                         ELSE equipment END,
                     version = version + 1
                 WHERE version = $version
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &change.id)
            .bind("version", change.version)
            .bind("set_title", change.title.is_some())
            .bind("title", change.title.unwrap_or_default())
            .bind("set_description", change.description.is_some())
            .bind("description", tidy(change.description.flatten()))
            .bind("set_location", change.location.is_some())
            .bind("location", tidy(change.location.flatten()))
            .bind("set_severity", severity.is_some())
            .bind("severity", severity.unwrap_or_default())
            .bind("set_stops_use", change.stops_use.is_some())
            .bind("stops_use", change.stops_use.unwrap_or(false))
            .bind("set_equipment", equipment.is_some())
            .bind("equipment", equipment.flatten()),
    )
    .await?;
    if !wrote {
        return Err(stale_or_gone(handle, &change.id).await);
    }
    fault(handle, &change.id).await
}

/// A fault moved on from the state it is in, at the version the caller saw.
/// Somebody who moved it first leaves this one with nothing to move.
async fn moved(
    handle: &Handle,
    at: &At,
    from: &[&str],
    to: &str,
    resolution: Option<String>,
) -> Result<Fault> {
    let held = fault(handle, &at.id).await?;
    company::write_company(handle, Some(&held.company))?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('equipment_fault', $id) SET
                     state = $to,
                     resolved_at = IF $to = 'resolved' THEN time::now() ELSE resolved_at END,
                     resolution = IF $to = 'resolved' THEN $resolution ?? NONE ELSE resolution END,
                     version = version + 1
                 WHERE version = $version AND state IN $from
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &at.id)
            .bind("version", at.version)
            .bind("from", from.to_vec())
            .bind("to", to)
            .bind("resolution", tidy(resolution)),
    )
    .await?;
    if wrote {
        return fault(handle, &at.id).await;
    }
    let now = fault(handle, &at.id).await?;
    Err(if now.version != at.version {
        AppError::new("equipment.stale")
            .with("id", &at.id)
            .on_field("version")
    } else if now.state == "resolved" {
        AppError::new("equipment.fault_closed").on_field("state")
    } else {
        AppError::conflict("equipment.fault_cannot_move")
            .with("from", format!("equipment.fault_state.{}", now.state))
            .with("to", format!("equipment.fault_state.{to}"))
            .on_field("state")
    })
}

pub async fn acknowledge(handle: &Handle, at: At) -> Result<Fault> {
    moved(handle, &at, &["reported"], "acknowledged", None).await
}

pub async fn start(handle: &Handle, at: At) -> Result<Fault> {
    moved(handle, &at, &["acknowledged"], "in_progress", None).await
}

/// Resolved from any open state, the instant stamped once, and its reporter
/// told. Resolving stays a person's act: finishing the work does not.
pub async fn resolve(handle: &Handle, resolving: Resolving) -> Result<Fault> {
    let at = At {
        id: resolving.id,
        version: resolving.version,
    };
    let done = moved(
        handle,
        &at,
        &["reported", "acknowledged", "in_progress"],
        "resolved",
        resolving.resolution,
    )
    .await?;
    let mut told = Message::to(
        To::Person(done.reporter.clone()),
        "equipment.notice.fault_resolved",
    )
    .at(Level::Info);
    told.params = Some(serde_json::json!({ "title": done.title }));
    told.link = Some("screen:equipment.faults".into());
    told.about = Some(format!("equipment_fault:{}", done.id));
    if let Err(err) = notify::raise(handle, told).await {
        tracing::warn!(code = %err.code, "a reporter was not told their fault was resolved");
    }
    Ok(done)
}

/// One corrective request for the fault's instrument, in one write with the
/// link: the fault's title and words, a priority from its severity, and the
/// fault acknowledged if it was still only reported.
pub async fn open_request(handle: &Handle, at: At) -> Result<Fault> {
    let held = fault(handle, &at.id).await?;
    let company_id = company::write_company(handle, Some(&held.company))?;
    let id = ids::new_id();
    handle
        .guarded(
            "LET $f = (SELECT * FROM ONLY type::record('equipment_fault', $fault));
             IF $f = NONE {
                 THROW '{\"code\":\"equipment.fault_not_found\"}'
             };
             IF $f.version != $version {
                 THROW '{\"code\":\"equipment.stale\",\"field\":\"version\"}'
             };
             IF $f.state = 'resolved' {
                 THROW '{\"code\":\"equipment.fault_closed\",\"field\":\"state\"}'
             };
             IF $f.equipment = NONE {
                 THROW '{\"code\":\"equipment.fault_needs_an_instrument\",\"field\":\"equipment\"}'
             };
             IF $f.request != NONE {
                 THROW '{\"code\":\"equipment.fault_linked_already\",\"field\":\"request\"}'
             };
             LET $eq = record::id($f.equipment);
             LET $team = (SELECT VALUE team FROM type::record('equipment', $eq))[0];
             CREATE type::record('maintenance_request', $id) SET
                 company = type::record('company', $company),
                 equipment = $f.equipment, title = $f.title,
                 description = $f.description, kind = 'corrective',
                 priority = { low: 'low', medium: 'normal', high: 'high',
                              critical: 'urgent' }[$f.severity] ?? 'normal',
                 team = $team;
             UPDATE type::record('equipment_fault', $fault) SET
                 request = type::record('maintenance_request', $id),
                 state = IF state = 'reported' THEN 'acknowledged' ELSE state END,
                 version = version + 1;",
        )
        .bind("fault", &at.id)
        .bind("company", company_id)
        .bind("version", at.version)
        .bind("id", &id)
        .run()
        .await?;
    fault(handle, &at.id).await
}

/// The fault put with a request already open for its instrument.
pub async fn link(handle: &Handle, linking: Linking) -> Result<Fault> {
    let held = fault(handle, &linking.id).await?;
    let request = crate::actions::request(handle, &linking.request).await?;
    company::write_company(handle, Some(&held.company))?;
    company::write_company(handle, Some(&request.company))?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('equipment_fault', $id) SET
                     request = type::record('maintenance_request', $request),
                     version = version + 1
                 WHERE version = $version
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &linking.id)
            .bind("version", linking.version)
            .bind("request", &linking.request),
    )
    .await
    .map_err(|err| {
        if err.code == "db.invalid_value" && err.field.as_deref() == Some("request") {
            AppError::new("equipment.request_not_found").on_field("request")
        } else {
            err
        }
    })?;
    if !wrote {
        return Err(stale_or_gone(handle, &linking.id).await);
    }
    fault(handle, &linking.id).await
}

/// A page of faults: open before resolved, the most severe first, then the
/// newest; narrowed on the server.
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: FaultFilter,
    reader: &str,
) -> Result<Listing<Fault>> {
    let mut conditions: Vec<&str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    match filter.state.as_deref().map(str::trim) {
        None | Some("") | Some("open") => conditions.push("state != 'resolved'"),
        Some("all") => {}
        Some(state) if STATES.contains(&state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::Value::String(state.to_string())));
        }
        Some(state) => {
            return Err(AppError::new("equipment.unknown_state")
                .with("state", state)
                .on_field("state"));
        }
    }
    if let Some(given) = tidy(filter.severity).filter(|s| s != "all") {
        let severity = severity(Some(given))?;
        conditions.push("severity = $severity");
        binds.push(("severity", serde_json::Value::String(severity)));
    }
    let of = match (tidy(filter.of), tidy(filter.equipment)) {
        (Some(id), _) => Some(id),
        (None, Some(code)) => Some(instrument(handle, &code).await?),
        (None, None) => None,
    };
    if let Some(id) = of {
        conditions.push("equipment = type::record('equipment', $equipment)");
        binds.push(("equipment", serde_json::Value::String(id)));
    }
    if filter.mine {
        conditions.push("reporter = type::record('app_user', $me)");
        binds.push(("me", serde_json::Value::String(reader.to_string())));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(title) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(equipment.code ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        Source {
            table: "equipment_fault",
            fields: FAULT_FIELDS,
            order_by: "list_key",
            sort_key: SortKey::Text,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Fault| Cursor::at(row.list_key.clone(), row.id.clone()),
    )
    .await
}

/// The managers are told of a fault that says an instrument cannot be used,
/// once per fault: a declared rule, so a workspace that turned it off keeps
/// it off.
pub async fn seed_fault_stops_use(handle: &Handle) -> Result<usize> {
    notify::ensure_company_rule(
        handle,
        notify::NewRule {
            key: "equipment.fault_stops_use".into(),
            name: "A fault says an instrument cannot be used".into(),
            query: "SELECT record::id(id) AS id, \
                    record::id(equipment.company ?? type::record('company', 'the')) AS company_id, \
                    title, equipment.code AS equipment \
                    FROM equipment_fault \
                    WHERE stops_use = true AND state != 'resolved' AND equipment != NONE"
                .into(),
            code: "equipment.alert.fault_stops_use".into(),
            level: Some(Level::Warning),
            role: Some(xlarge_platform::identity::Role::Manager),
            link: Some("screen:equipment.faults".into()),
        },
        crate::actions::COMPANY,
    )
    .await?;
    Ok(1)
}

fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            // Anybody signed in, staff included, as asking for material is
            // (`purchase.own`): the reporter is the session.
            name: "equipment.report_fault",
            permission: "equipment.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say that something is broken, with the instrument if it is known",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewFault = xlarge_platform::wire::read(input)?;
                    answer(report(ctx.handle(), &ctx.principal().user, input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.faults",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of faults: open first, the most severe first, then the newest",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: FaultFilter = xlarge_platform::wire::read(input)?;
                    answer(list(ctx.handle(), page, filter, &ctx.principal().user).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.fault",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One fault, with the state of the work that fixes it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    answer(fault(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.update_fault",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what an open fault says",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: FaultChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&fault(ctx.handle(), &change.id).await?);
                    answer(update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.acknowledge_fault",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say a reported fault has been seen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&fault(ctx.handle(), &at.id).await?);
                    answer(acknowledge(ctx.handle(), at).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.start_fault",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say work on a fault has begun",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&fault(ctx.handle(), &at.id).await?);
                    answer(start(ctx.handle(), at).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.resolve_fault",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say a fault is fixed, with what was done; its reporter is told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let resolving: Resolving = xlarge_platform::wire::read(input)?;
                    ctx.remember(&fault(ctx.handle(), &resolving.id).await?);
                    answer(resolve(ctx.handle(), resolving).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.fault_request",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the maintenance work that fixes a fault, linked to it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&fault(ctx.handle(), &at.id).await?);
                    answer(open_request(ctx.handle(), at).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.link_fault",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a fault with maintenance work already open for its instrument",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let linking: Linking = xlarge_platform::wire::read(input)?;
                    ctx.remember(&fault(ctx.handle(), &linking.id).await?);
                    answer(link(ctx.handle(), linking).await?)
                })
            },
        },
    ]
}
