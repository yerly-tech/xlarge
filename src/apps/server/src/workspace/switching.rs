//! The owner switches modules, apps, kinds and bundles.

use super::*;

/// Switch one app on while the trial is still running, and only an app the
/// plan covers. The ten-app cap is the sign-up's, not this screen's.
pub(super) async fn switch_app(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let platform = ctx.platform().await?;
    let Some(plan) = xlarge_platform::plan::of(&platform, ctx.tenant().as_str()).await? else {
        return Err(AppError::forbidden("workspace.trial_over"));
    };
    let today = ctx.today().to_string();
    if !trial_is_open(&plan, &today) {
        return Err(AppError::forbidden("workspace.trial_over"));
    }
    let key = id.trim();
    if key.is_empty() {
        return Err(AppError::new("sign_up.no_such_app").on_field("id"));
    }
    let manifests = modules::manifests()?;
    let target =
        xlarge_catalog::apps::modules_of(&plan.plan, &[key.to_string()], &facts(&manifests))
            .map_err(refused)?;
    let ordered: Vec<String> = manifests
        .iter()
        .filter(|manifest| target.contains(&manifest.key))
        .map(|manifest| manifest.key.clone())
        .collect();
    let switched =
        entitlement::switch_on_in(&platform, ctx.tenant().as_str(), &ordered, "trial").await?;
    entitlement::clear_read_only_in(&platform, ctx.tenant().as_str(), &ordered).await?;
    let handle = ctx.db().tenant_as_server(ctx.tenant()).await?;
    for module in &switched {
        modules::switched_on(&handle, module).await?;
    }
    Ok(serde_json::json!({ "id": key, "on": true }))
}

/// The owner chooses the app the free plan keeps. The one the trial used
/// most is already stored; this replaces it, and the apps that are no longer
/// kept become read-only. Nothing is switched off and nothing is deleted.
pub(super) async fn keep_app(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let platform = ctx.platform().await?;
    let Some(plan) = xlarge_platform::plan::of(&platform, ctx.tenant().as_str()).await? else {
        return Err(AppError::forbidden("workspace.trial_over"));
    };
    let today = ctx.today().to_string();
    if !still_choosing(&plan, &today) {
        return Err(AppError::forbidden("workspace.trial_over"));
    }
    let key = id.trim();
    let manifests = modules::manifests()?;
    let target = xlarge_catalog::apps::modules_for("ucretsiz", Some(key), &facts(&manifests))
        .map_err(refused)?;
    let ordered: Vec<String> = manifests
        .iter()
        .filter(|manifest| target.contains(&manifest.key))
        .map(|manifest| manifest.key.clone())
        .collect();
    let switched =
        entitlement::switch_on_in(&platform, ctx.tenant().as_str(), &ordered, "plan").await?;
    entitlement::clear_read_only_in(&platform, ctx.tenant().as_str(), &ordered).await?;
    let handle = ctx.db().tenant_as_server(ctx.tenant()).await?;
    for module in &switched {
        modules::switched_on(&handle, module).await?;
    }
    let mut readonly = Vec::new();
    for row in entitlement::list_in(&platform, ctx.tenant().as_str()).await? {
        if row.is_live()
            && !target.contains(&row.module)
            && xlarge_catalog::apps::app_of(&row.module).is_some()
        {
            readonly.push(row.module);
        }
    }
    entitlement::mark_read_only(&platform, ctx.tenant().as_str(), &readonly).await?;
    xlarge_platform::plan::set_kept(&platform, ctx.tenant().as_str(), key).await?;
    Ok(serde_json::json!({ "keptApp": key }))
}

pub(super) async fn one(ctx: &Ctx, key: &str) -> Result<serde_json::Value> {
    let manifests = modules::manifests()?;
    if let Some(manifest) = manifests
        .iter()
        .find(|m| m.key == key && !entitlement::is_platform(&m.key))
    {
        let free = Free::of(ctx).await?;
        let asked = waiting_for_the_team(ctx).await?;
        return Ok(serde_json::json!({ "module": row(ctx, &manifests, manifest, &free, &asked) }));
    }
    if xlarge_vertical_presets::coming()?
        .iter()
        .any(|c| c.key == key)
    {
        return Ok(serde_json::json!({ "module": coming_row(key) }));
    }
    Err(AppError::not_found("workspace.no_such_module").with("module", key))
}

/// Switch these on, with what they need: one transaction on the platform's
/// side, then each module's tables and starting rows, as the server
/// (`tenant_as_server`: a schema file may carry a `DEFINE SEQUENCE`).
async fn switched_on(ctx: &Ctx, keys: &[String]) -> Result<Vec<String>> {
    let platform = ctx.platform().await?;
    let switched = entitlement::switch_on_in(&platform, ctx.tenant().as_str(), keys, NOTE).await?;
    let handle = ctx.db().tenant_as_server(ctx.tenant()).await?;
    for key in &switched {
        modules::switched_on(&handle, key).await?;
    }
    Ok(switched)
}

/// Turn a module on because a manager granted an install request (spec 178).
/// The modules screen stays the owner's (`tenant.admin`). This is the answer
/// to a request, and it still refuses a paid module and a module the plan
/// does not include.
pub async fn turn_on_asked(ctx: &Ctx, key: &str) -> Result<()> {
    switch_on(ctx, key).await.map(|_| ())
}

pub(super) async fn switch_on(ctx: &Ctx, key: &str) -> Result<serde_json::Value> {
    when_a_plan_decides(ctx).await?;
    if entitlement::is_held_back(key) {
        return Err(AppError::forbidden(NOT_OFFERED));
    }
    let keys = owner_modules(ctx.db(), &[key.to_owned()]).await?;
    let switched = switched_on(ctx, &keys).await?;
    Ok(serde_json::json!({ "id": key, "switched": switched }))
}

/// Validate a selection before spending a demo slot. The same rules and
/// dependency order apply to a single switch on the owner's screen.
pub(crate) async fn owner_modules(db: &Db, keys: &[String]) -> Result<Vec<String>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let manifests = modules::manifests()?;
    let free = Free::on(db).await?;
    for key in keys {
        let manifest = manifests
            .iter()
            .find(|m| m.key == *key && !entitlement::is_platform(&m.key))
            .ok_or_else(|| AppError::not_found("workspace.no_such_module").with("module", key))?;
        if manifest.edition != Edition::Community {
            return Err(AppError::forbidden("workspace.not_in_this_edition").with("module", key));
        }
        if free.paid(manifest) {
            return Err(AppError::forbidden("workspace.paid").with("module", key));
        }
    }
    Ok(given(&manifests, keys))
}

/// One owner transaction for the selection already checked by owner_modules.
pub(crate) async fn add_to_demo(ctx: &Ctx, keys: &[String]) -> Result<()> {
    when_a_plan_decides(ctx).await?;
    switched_on(ctx, keys).await?;
    Ok(())
}

pub(super) async fn switch_off(ctx: &Ctx, key: &str) -> Result<serde_json::Value> {
    when_a_plan_decides(ctx).await?;
    let manifests = modules::manifests()?;
    let manifest = manifests
        .iter()
        .find(|m| m.key == key && !entitlement::is_platform(&m.key))
        .ok_or_else(|| AppError::not_found("workspace.no_such_module").with("module", key))?;
    if manifest.edition != Edition::Community {
        return Err(AppError::forbidden("workspace.not_in_this_edition").with("module", key));
    }
    if Free::of(ctx).await?.paid(manifest) {
        return Err(AppError::forbidden("workspace.paid").with("module", key));
    }
    let platform = ctx.platform().await?;
    entitlement::switch_off_in(
        &platform,
        ctx.tenant().as_str(),
        key,
        &dependents(&manifests, key),
    )
    .await?;
    Ok(serde_json::json!({ "id": key, "switched": [key] }))
}

pub(super) async fn everything_on(ctx: &Ctx) -> Result<serde_json::Value> {
    when_a_plan_decides(ctx).await?;
    let manifests = modules::manifests()?;
    let free = Free::of(ctx).await?;
    let every: Vec<String> = manifests
        .iter()
        .filter(|m| free.gives(m) && !entitlement::is_platform(&m.key))
        .map(|m| m.key.clone())
        .collect();
    let switched = switched_on(ctx, &every).await?;
    Ok(serde_json::json!({ "id": "everything", "switched": switched }))
}

/// `kind.cafe` or `bundle.erp`, as the screens name them.
fn preset_named(id: &str) -> Result<(&'static str, Preset)> {
    let missing = || AppError::not_found("workspace.no_such_preset").with("preset", id);
    let (what, key) = id.split_once('.').ok_or_else(missing)?;
    let (what, all) = match what {
        "kind" => ("kind", kinds()?),
        "bundle" => ("bundle", bundles()?),
        _ => return Err(missing()),
    };
    let preset = all.into_iter().find(|p| p.key == key).ok_or_else(missing)?;
    Ok((what, preset))
}

pub(super) async fn preset(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let (what, preset) = preset_named(id)?;
    let manifests = modules::manifests()?;
    let free = Free::of(ctx).await?;
    let coming: Vec<String> = xlarge_vertical_presets::coming()?
        .into_iter()
        .map(|c| c.key)
        .collect();
    let mut rows: Vec<serde_json::Value> = given(&manifests, &preset.modules)
        .iter()
        .filter_map(|key| manifests.iter().find(|m| &m.key == key))
        .map(|m| {
            serde_json::json!({
                "id": m.key,
                "name": name_of(m),
                "state": if ctx.workspace_has(&m.key) {
                    "on"
                } else if free.gives(m) {
                    "added"
                } else {
                    "paid"
                },
            })
        })
        .collect();
    rows.extend(
        preset
            .modules
            .iter()
            .filter(|key| coming.contains(key))
            .map(|key| {
                serde_json::json!({
                    "id": key,
                    "name": format!("workspace.coming.{key}"),
                    "state": "coming",
                })
            }),
    );
    let note = note_of(what, &preset.key);
    let mut shown = preset_row(what, &preset);
    shown["kind"] = serde_json::json!(what);
    shown["applied"] = serde_json::json!(seed::already(ctx.handle(), &note).await?);
    shown["adds"] = serde_json::json!(rows.iter().filter(|r| r["state"] == "added").count());
    if free.0.is_some() {
        shown["paid"] = serde_json::json!(rows.iter().filter(|r| r["state"] == "paid").count());
    }
    Ok(serde_json::json!({ "preset": shown, "modules": rows }))
}

pub(super) async fn apply(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    when_a_plan_decides(ctx).await?;
    let (what, preset) = preset_named(id)?;
    let manifests = modules::manifests()?;
    let free = Free::of(ctx).await?;
    // What the hosted service gives for nothing; the paid ones the preset
    // shows are asked for one by one (spec 084).
    let switched = switched_on(
        ctx,
        &free.keep(&manifests, given(&manifests, &preset.modules)),
    )
    .await?;
    remember(ctx.handle(), what, &preset).await?;
    Ok(serde_json::json!({ "id": id, "switched": switched }))
}
