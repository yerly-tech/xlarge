//! What the modules screen lists: one module, one app, and the whole screen.

use super::*;

/// What the screen says of a module this server holds back, and the refusal to
/// switch it on.
pub(super) use entitlement::NOT_OFFERED;

/// A module's own name (`<key>.module_name`), which every module carries in
/// every language: the first entry it puts in the menu named sales "Quotes"
/// and quality "Nonconformities", which is not what is switched on.
pub(super) fn name_of(manifest: &ModuleManifest) -> String {
    format!("{}.module_name", manifest.key)
}

/// The menu group a module's first entry is in, or the system's.
fn group_of(manifest: &ModuleManifest) -> String {
    manifest
        .extends
        .nav
        .iter()
        .min_by_key(|entry| entry.order)
        .map_or_else(|| "system".to_string(), |entry| entry.group.clone())
}

fn names(manifests: &[ModuleManifest], keys: &[String]) -> Vec<String> {
    keys.iter()
        .map(|key| {
            manifests
                .iter()
                .find(|m| &m.key == key)
                .map_or_else(|| format!("workspace.coming.{key}"), name_of)
        })
        .collect()
}

/// Whether a person may write to the team from this server (spec 036), which
/// is where a paid module is asked for.
pub(super) fn team_here() -> bool {
    xlarge_door::helper::opened().is_some_and(|helper| helper.team)
}

/// The paid modules this person asked the team for, still waiting for an
/// answer.
pub(super) async fn waiting_for_the_team(ctx: &Ctx) -> Result<BTreeSet<String>> {
    if !team_here() || ctx.principal().kind != "person" {
        return Ok(BTreeSet::new());
    }
    Ok(xlarge_platform::support::mine(ctx.handle(), ctx.actor())
        .await?
        .into_iter()
        .filter(|thread| thread.state == "open")
        .filter_map(|thread| {
            thread
                .screen?
                .strip_prefix("workspace.module:")
                .map(str::to_string)
        })
        .collect())
}

/// The modules switched on here, each by its own row: what `switch_off` reads.
/// One whose dependency's term ended is among them, though nobody can open it.
pub(super) async fn granted(ctx: &Ctx) -> Result<BTreeSet<String>> {
    let rows = entitlement::list_in(&ctx.platform().await?, ctx.tenant().as_str()).await?;
    Ok(entitlement::granted(&rows))
}

/// One module as the screens show it. `granted` is what is switched on
/// (`granted`), which the two sentences about switching off go by.
pub(super) fn row(
    ctx: &Ctx,
    manifests: &[ModuleManifest],
    manifest: &ModuleManifest,
    free: &Free,
    asked: &BTreeSet<String>,
    granted: &BTreeSet<String>,
) -> serde_json::Value {
    let key = manifest.key.as_str();
    let on = ctx.workspace_has(key);
    let community = manifest.edition == Edition::Community;
    let paid = free.paid(manifest);
    let waiting = asked.contains(key);
    let held = entitlement::is_held_back(key);
    let needed_by: Vec<String> = dependents(manifests, key)
        .into_iter()
        .filter(|other| granted.contains(other))
        .collect();
    let also: Vec<String> = given(manifests, std::slice::from_ref(&manifest.key))
        .into_iter()
        .filter(|other| other != key && !ctx.workspace_has(other))
        .collect();
    let state = match (on, paid, community) {
        _ if held => "not_offered",
        (true, true, _) => "on_paid",
        (true, false, _) => "on",
        (false, true, _) if waiting => "asked",
        (false, true, _) => "paid",
        (false, false, true) => "off",
        (false, false, false) => "enterprise",
    };
    serde_json::json!({
        "id": key,
        "module": key,
        "name": name_of(manifest),
        "stage": manifest.stage.map(|stage| stage.as_str()),
        // Why it cannot be switched on, where the server does not offer it.
        "about": if held {
            NOT_OFFERED.to_string()
        } else {
            format!("{key}.module_about")
        },
        "group": group_of(manifest),
        "state": state,
        "needs": names(manifests, &manifest.depends_on),
        "worksWith": names(manifests, &manifest.uses),
        "neededBy": names(manifests, &needed_by),
        "alsoOn": names(manifests, &also),
        "mayOn": free.gives(manifest) && !on && !held,
        // An enterprise module, and on the hosted service a paid one, is the
        // operator's to give and take; the owner's screen only shows it, and
        // asks for a paid one. One that waits for what it needs is still
        // switched on, and may be switched off to let go of what it holds.
        "mayOff": free.gives(manifest)
            && granted.contains(key)
            && !held
            && needed_by.is_empty(),
        "mayAsk": paid && !on && !waiting && !held && team_here(),
    })
}

/// A module still to come, as the screens show it.
pub(super) fn coming_row(key: &str) -> serde_json::Value {
    serde_json::json!({
        "id": key,
        "module": key,
        "name": format!("workspace.coming.{key}"),
        "about": "workspace.text.coming",
        "group": null,
        "state": "coming",
        "needs": [],
        "worksWith": [],
        "neededBy": [],
        "alsoOn": [],
        "mayOn": false,
        "mayOff": false,
        "mayAsk": false,
    })
}

pub(super) fn preset_row(what: &str, preset: &Preset) -> serde_json::Value {
    let key = &preset.key;
    serde_json::json!({
        "id": format!("{what}.{key}"),
        "name": format!("workspace.{what}.{key}"),
        "about": (what == "bundle").then(|| format!("workspace.bundle_about.{key}")),
    })
}

fn app_rows(
    ctx: &Ctx,
    plan: &xlarge_platform::plan::WorkspacePlan,
    target: &BTreeSet<String>,
    manifests: &[ModuleManifest],
    open_trial: bool,
) -> Vec<serde_json::Value> {
    let present: BTreeSet<&str> = manifests
        .iter()
        .map(|manifest| manifest.key.as_str())
        .collect();
    xlarge_catalog::apps::catalog()
        .apps
        .iter()
        .map(|app| {
            let here: Vec<&str> = app
                .modules
                .iter()
                .map(String::as_str)
                .filter(|key| present.contains(key))
                .collect();
            let on = here.iter().any(|key| ctx.workspace_has(key));
            let covered = !here.is_empty() && here.iter().all(|key| target.contains(*key));
            let state = if here.is_empty() {
                if app.edition != "community" && plan.plan != "kurumsal" {
                    "needs_kurumsal"
                } else {
                    "not_in_this_edition"
                }
            } else if here.iter().any(|key| entitlement::is_held_back(key)) {
                "not_offered"
            } else if here.iter().any(|key| ctx.is_read_only(key)) {
                "read_only"
            } else if open_trial {
                if on {
                    "on"
                } else if app.edition != "community" && plan.plan != "kurumsal" {
                    "needs_kurumsal"
                } else {
                    "off"
                }
            } else if plan.grandfathered && on && !covered {
                "grandfathered"
            } else if covered {
                "included"
            } else if app.edition != "community" {
                "needs_kurumsal"
            } else {
                "needs_standart"
            };
            serde_json::json!({
                "id": app.key,
                "name": format!("app.{}.name", app.key),
                "about": format!("app.{}.sentence", app.key),
                "state": state,
            })
        })
        .collect()
}

/// The whole screen: every module of the build, those still to come, and the
/// kinds and bundles an owner may apply. With a plan, the apps instead.
pub(super) async fn listed(ctx: &Ctx) -> Result<serde_json::Value> {
    let manifests = modules::manifests()?;
    let free = Free::of(ctx).await?;
    let asked = waiting_for_the_team(ctx).await?;
    let granted = granted(ctx).await?;
    let mut rows: Vec<(usize, usize, serde_json::Value)> = manifests
        .iter()
        .enumerate()
        .filter(|(_, m)| !entitlement::is_platform(&m.key))
        .map(|(at, m)| {
            (
                xlarge_door::shell::group_rank(&group_of(m)),
                at,
                row(ctx, &manifests, m, &free, &asked, &granted),
            )
        })
        .collect();
    rows.sort_by_key(|(rank, at, _)| (*rank, *at));
    let rows: Vec<serde_json::Value> = rows.into_iter().map(|(_, _, row)| row).collect();
    // Those still to come in a list of their own, by name: one sentence says
    // what coming means for all of them.
    let coming: Vec<serde_json::Value> = xlarge_vertical_presets::coming()?
        .iter()
        .map(|coming| coming_row(&coming.key))
        .collect();
    let everything = manifests
        .iter()
        .filter(|m| free.gives(m) && !entitlement::is_platform(&m.key))
        .all(|m| ctx.workspace_has(&m.key) || entitlement::is_held_back(&m.key));
    let on = rows
        .iter()
        .filter(|r| r["state"] == "on" || r["state"] == "on_paid")
        .count();
    let stored = xlarge_platform::plan::of(&ctx.platform().await?, ctx.tenant().as_str()).await?;
    let today = ctx.today().to_string();
    let open_trial = stored
        .as_ref()
        .is_some_and(|plan| trial_is_open(plan, &today));
    let choosing = stored
        .as_ref()
        .is_some_and(|plan| still_choosing(plan, &today));
    let menu_default = xlarge_platform::simple::default_of(ctx.handle()).await?;
    let (plan_value, grandfathered, apps) = match &stored {
        None => (serde_json::Value::Null, false, Vec::new()),
        Some(plan) => {
            let target = xlarge_catalog::apps::modules_for(
                &plan.plan,
                plan.kept_app.as_deref(),
                &facts(&manifests),
            )
            .map_err(refused)?;
            (
                serde_json::json!({
                    "name": xlarge_platform::plan::name_code(&plan.plan),
                    "key": plan.plan,
                    "paidUntil": plan.paid_until,
                    "keptApp": plan.kept_app,
                }),
                plan.grandfathered,
                app_rows(ctx, plan, &target, &manifests, open_trial),
            )
        }
    };
    Ok(serde_json::json!({
        // Not `rows`: a screen's query answer with `rows` is read as a
        // list's page, and the kinds and bundles beside it would be lost.
        "modules": rows,
        "coming": coming,
        "kinds": kinds()?.iter().map(|k| preset_row("kind", k)).collect::<Vec<_>>(),
        "bundles": bundles()?
            .iter()
            .map(|b| preset_row("bundle", b))
            .collect::<Vec<_>>(),
        "on": on,
        "mayAll": !everything,
        // Whether some modules here are paid, which the screen says once.
        "hosted": free.0.is_some(),
        // No plan is null, so a server of one's own keeps the module list.
        // `grandfathered` is false then too, and a false value stays hidden.
        "plan": plan_value,
        "grandfathered": grandfathered,
        "apps": apps,
        "trial": open_trial,
        "choosing": choosing,
        // What anyone who has not chosen sees first (spec 153).
        "menuDefault": menu_default.as_str(),
    }))
}

/// A trial still running: the plan is the one a sign-up starts on, and today
/// is before the day it ends.
pub(super) fn trial_is_open(plan: &xlarge_platform::plan::WorkspacePlan, today: &str) -> bool {
    matches!(plan.plan.as_str(), "standart" | "kurumsal")
        && plan.trial_ends.as_deref().is_some_and(|ends| today < ends)
}

/// The ninety days after a trial, while the owner may still choose the app
/// the free plan keeps.
pub(super) fn still_choosing(plan: &xlarge_platform::plan::WorkspacePlan, today: &str) -> bool {
    plan.plan == "ucretsiz"
        && plan
            .readonly_until
            .as_deref()
            .is_some_and(|until| today < until)
}

/// This build carries an enterprise module. The community binary never does.
pub fn has_enterprise() -> bool {
    if !crate::extras::all().is_empty() {
        return true;
    }
    modules::manifests().ok().is_some_and(|list| {
        list.iter()
            .any(|manifest| manifest.edition == Edition::Enterprise)
    })
}
