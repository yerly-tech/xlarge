use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::{ActionDef, Registry, conceal, is_unnamed, mark, redact};

/// Say, before a write's handler runs, that it is about to happen (ADR 0011).
/// Who, which action, about which record when the input names it, and which
/// fields were sent: never what they held, because the handler has not yet
/// said which of them are personal.
pub(super) async fn open(
    registry: &Registry,
    ctx: &Ctx,
    def: &ActionDef,
    input: &serde_json::Value,
) -> Result<crate::audit::Opened> {
    let subject = registry.subject_of(def.name).and_then(|about| {
        input
            .get(about.id)
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
            .map(|id| crate::audit::Subject {
                kind: about.kind.to_string(),
                id: id.to_string(),
            })
    });
    let nobody;
    let (principal, asked) = if is_unnamed(def.name) {
        nobody = crate::identity::Principal {
            user: String::new(),
            email: String::new(),
            kind: "unnamed".into(),
            session: None,
            ..ctx.principal().clone()
        };
        (&nobody, None)
    } else {
        let mut fields: Vec<&String> = input
            .as_object()
            .map(|fields| fields.keys().collect())
            .unwrap_or_default();
        fields.sort();
        (
            ctx.principal(),
            Some(serde_json::json!({ "asked": fields })),
        )
    };
    crate::audit::open_asked(
        ctx.handle(),
        crate::audit::Record {
            tenant: ctx.tenant().as_str(),
            action: def.name,
            principal,
            input: asked,
            before: None,
            after: None,
            subject,
        },
        &asked_by(ctx, def),
    )
    .await
}

/// Who the chain says asked for this write. Nobody for one sent without a
/// name, which says no account at all.
fn asked_by(ctx: &Ctx, def: &ActionDef) -> Vec<String> {
    if is_unnamed(def.name) {
        return Vec::new();
    }
    ctx.asked_by()
}

/// Leave the entry that says this happened, and close the open write with it.
///
/// A failure here does not fail the call: the change is already made, and
/// answering with an error would invite a caller to do it twice. The write
/// stays open, so the chain takes it in as one that began and was not seen to
/// end, and the log has the whole entry that could not be written.
pub(super) async fn record(
    registry: &Registry,
    ctx: &Ctx,
    def: &ActionDef,
    input: serde_json::Value,
    result: &serde_json::Value,
    opened: &crate::audit::Opened,
) {
    // A secret never reaches the chain. The chain is append-only by design, so a
    // password written into it could never be taken out again, and every copy of
    // the database, every takeout and every auditor would carry it. The fact that
    // a password was set is the record; what it was set to is not.
    //
    // Personal data is the same shape of problem with a softer edge: a phone
    // number written into the chain could never be erased when the person
    // leaves. So the chain says what happened to it — set, cleared, changed,
    // unchanged — and not what it was.
    let before = ctx.remembered().map(redact);
    // The record this is about, where the module said to look (spec 008). An
    // id is never a secret nor personal, so it is read before either is hidden.
    let subject = registry.subject_of(def.name).and_then(|about| {
        [Some(result), before.as_ref(), Some(&input)]
            .into_iter()
            .flatten()
            .find_map(|value| {
                value
                    .get(about.id)
                    .and_then(serde_json::Value::as_str)
                    .filter(|id| !id.is_empty())
            })
            .map(|id| crate::audit::Subject {
                kind: about.kind.to_string(),
                id: id.to_string(),
            })
    });
    // What the action declares, and what this call found out (spec 134: a
    // field of the workspace's own marked personal).
    let found = ctx.personal_fields();
    let personal: Vec<&str> = def
        .personal
        .iter()
        .copied()
        .chain(found.iter().map(String::as_str))
        .collect();
    let input = conceal(&personal, redact(input));
    let result = mark(&personal, before.as_ref(), redact(result.clone()));
    // A write sent without a name (spec 129: a suggestion) is in the chain as
    // that something was written, by nobody, with neither what nor who.
    let nobody;
    let (principal, input, result, before) = if is_unnamed(def.name) {
        nobody = crate::identity::Principal {
            user: String::new(),
            email: String::new(),
            kind: "unnamed".into(),
            session: None,
            ..ctx.principal().clone()
        };
        (
            &nobody,
            serde_json::Value::Null,
            serde_json::Value::Null,
            None,
        )
    } else {
        (ctx.principal(), input, result, before)
    };
    let entry = crate::audit::Record {
        tenant: ctx.tenant().as_str(),
        action: def.name,
        principal,
        input: as_object(input.clone()),
        before: before.map(|before| conceal(&personal, before)),
        after: as_object(result.clone()),
        subject,
    };
    // Cloned before the entry is moved into the chain. A rule sees the same
    // record the chain does, and a failure of a rule does not undo the write.
    let told = entry.subject.clone();
    let earlier = entry.before.clone();
    let later = entry.after.clone();
    if let Err(err) = crate::audit::write_opened_asked(opened, entry, &asked_by(ctx, def)).await {
        // The write is still open, so the chain takes it in as unfinished;
        // what it answered is here, because the chain will not have it.
        tracing::error!(
            action = def.name,
            tenant = ctx.tenant().as_str(),
            actor = ctx.principal().user,
            error = %err,
            input = %input,
            result = %result,
            "AUDIT NOT WRITTEN: a change was made and its entry failed; the chain will say only that it began"
        );
    } else if let Some(subject) = told {
        let after = later.unwrap_or(serde_json::Value::Null);
        if let Err(err) = crate::automation::after_write(
            registry,
            ctx,
            &subject.kind,
            &subject.id,
            earlier.as_ref(),
            &after,
        )
        .await
        {
            tracing::error!(
                action = def.name,
                model = subject.kind,
                id = subject.id,
                error = %err,
                "an automation rule could not be considered; the write it followed had already happened"
            );
        }
    }
}

/// A read by an agent from outside, in the chain: the action, what it was
/// asked with (secrets and personal fields hidden, as a write's input is), and
/// how many records it answered.
pub(super) async fn record_a_read(
    ctx: &Ctx,
    def: &ActionDef,
    input: serde_json::Value,
    result: &serde_json::Value,
) {
    let records = result
        .get("rows")
        .or_else(|| result.get("items"))
        .and_then(serde_json::Value::as_array)
        .map(Vec::len)
        .unwrap_or(1);
    let entry = crate::audit::Record {
        tenant: ctx.tenant().as_str(),
        action: def.name,
        principal: ctx.principal(),
        input: as_object(conceal(def.personal, redact(input))),
        before: None,
        after: Some(serde_json::json!({ "read": true, "records": records })),
        subject: None,
    };
    if let Err(err) = crate::audit::write(ctx.handle(), entry).await {
        tracing::error!(
            action = def.name,
            tenant = ctx.tenant().as_str(),
            actor = ctx.principal().user,
            error = %err,
            "AUDIT NOT WRITTEN: an agent from outside read and the chain does not say so"
        );
    }
}
/// The audit columns hold objects. Anything else is wrapped, because an action
/// that answers with a list or a number still has to be recordable.
fn as_object(value: serde_json::Value) -> Option<serde_json::Value> {
    match value {
        serde_json::Value::Null => None,
        object @ serde_json::Value::Object(_) => Some(object),
        other => Some(serde_json::json!({ "value": other })),
    }
}

/// A guest's action is handed the record their pass is for, as `record`, by
/// the platform and never by the request (spec 032). A request that names
/// another record is refused rather than quietly turned round, so a phone that
/// thinks it is at table 5 finds out it is not.
pub(super) fn the_guest_s_record(
    ctx: &Ctx,
    mut input: serde_json::Value,
) -> Result<serde_json::Value> {
    let Some(record) = ctx.principal().guest.as_deref() else {
        return Ok(input);
    };
    match input.get("record") {
        None | Some(serde_json::Value::Null) => {}
        Some(asked) if asked.as_str() == Some(record) => {}
        Some(_) => {
            return Err(AppError::forbidden("guest.not_yours").on_field("record"));
        }
    }
    match input.as_object_mut() {
        Some(fields) => {
            fields.insert("record".into(), record.into());
        }
        None => input = serde_json::json!({ "record": record }),
    }
    Ok(input)
}
