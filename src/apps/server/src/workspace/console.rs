//! What the console does here: the plan, the billing, giving and taking back a module, and the owner's ask.

use super::*;

/// What the console sets (spec 145).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Setting {
    plan: String,
    #[serde(default)]
    paid_until: Option<String>,
    #[serde(default)]
    kept_app: Option<String>,
}

/// The console sets the plan. The entitlements are rewritten to what the
/// plan grants. Users are unlimited (spec 146): a seat count in the body is
/// ignored. Only a console account; the owner holds the permission and is
/// refused here.
pub(super) async fn set_plan(ctx: &Ctx, asked: Setting) -> Result<serde_json::Value> {
    if ctx.principal().kind != "console" {
        return Err(AppError::forbidden("plan.not_yours"));
    }
    let name = asked.plan.trim().to_string();
    if !xlarge_platform::plan::known(&name) {
        return Err(AppError::new("plan.unknown").with("plan", &name));
    }
    let kept_app = blank(asked.kept_app);
    let paid_until = match blank(asked.paid_until) {
        None => None,
        Some(typed) => {
            let date = chrono::NaiveDate::parse_from_str(&typed, "%Y-%m-%d")
                .map_err(|_| AppError::new("plan.bad_day").on_field("paid_until"))?;
            Some(date.format("%Y-%m-%d").to_string())
        }
    };
    let manifests = modules::manifests()?;
    let target = xlarge_catalog::apps::modules_for(&name, kept_app.as_deref(), &facts(&manifests))
        .map_err(refused)?;
    let platform = ctx.platform().await?;
    if let Some(before) = xlarge_platform::plan::of(&platform, ctx.tenant().as_str()).await? {
        ctx.remember(&before);
    }
    let kept = xlarge_platform::plan::keep_on(
        &platform,
        ctx.tenant().as_str(),
        xlarge_platform::plan::Draft::of(&name, paid_until, kept_app, false),
    )
    .await?;
    if xlarge_platform::tenant::get(ctx.db(), ctx.tenant().as_str())
        .await?
        .state()?
        == xlarge_platform::tenant::State::Trial
    {
        xlarge_platform::tenant::set_state(
            ctx.db(),
            ctx.tenant().as_str(),
            xlarge_platform::tenant::State::Active,
        )
        .await?;
    }
    // Tables are the server's work: a schema file may carry a `DEFINE
    // SEQUENCE`, which the workspace's own user is refused (spec 154).
    let handle = ctx.db().tenant_as_server(ctx.tenant()).await?;
    settle(&platform, &handle, ctx.tenant().as_str(), &target).await?;
    Ok(serde_json::json!({
        "plan": kept.plan,
        "paidUntil": kept.paid_until,
        "keptApp": kept.kept_app,
        "grandfathered": kept.grandfathered,
    }))
}

/// What the console sets for billing (spec 146). `role` is the console's own
/// word for who asked: an agent may not.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BillingAsked {
    #[serde(default)]
    apps: Vec<String>,
    #[serde(default)]
    bundles: Vec<String>,
    #[serde(default)]
    free_app: Option<String>,
    #[serde(default = "default_period")]
    period: String,
    #[serde(default)]
    paid_until: Option<String>,
    #[serde(default)]
    price_version: Option<i64>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    role: String,
}

fn default_period() -> String {
    "month".into()
}

/// The modules the billed apps, the free app and any bundle turn on.
fn billed_modules(
    billing: &xlarge_platform::prices::Billing,
    present: &[xlarge_catalog::apps::ModuleFact],
) -> Result<BTreeSet<String>> {
    let catalog = xlarge_catalog::apps::catalog();
    let mut apps = billing.apps.clone();
    if let Some(free) = &billing.free_app
        && !apps.iter().any(|app| app == free)
    {
        apps.push(free.clone());
    }
    for bundle in &billing.bundles {
        let Some(covered) = xlarge_catalog::apps::bundle_apps(bundle) else {
            return Err(AppError::new("price.unknown_bundle").with("bundle", bundle));
        };
        for app in covered {
            if !apps.iter().any(|known| known == &app) {
                apps.push(app);
            }
        }
    }
    for key in &apps {
        let Some(app) = catalog.apps.iter().find(|app| app.key == *key) else {
            return Err(AppError::new("price.unknown_app").with("app", key));
        };
        let any = app
            .modules
            .iter()
            .any(|module| present.iter().any(|fact| fact.key == *module));
        if !any {
            return Err(AppError::new("plan.not_in_this_plan").with("app", key));
        }
    }
    let enterprise = apps.iter().any(|key| {
        catalog
            .apps
            .iter()
            .any(|app| app.key == *key && app.edition == "enterprise")
    });
    let plan = if enterprise { "kurumsal" } else { "standart" };
    xlarge_catalog::apps::modules_of(plan, &apps, present).map_err(refused)
}

/// The console writes what the workspace pays. Entitlements follow the apps.
/// Grandfathering ends. A trial becomes an ordinary workspace, so the trial's
/// last day does not take the apps back. An agent is refused.
pub(super) async fn set_billing(ctx: &Ctx, asked: BillingAsked) -> Result<serde_json::Value> {
    if ctx.principal().kind != "console" {
        return Err(AppError::forbidden("plan.not_yours"));
    }
    match asked.role.trim().to_ascii_lowercase().as_str() {
        "owner" | "manager" => {}
        "agent" => return Err(AppError::forbidden("price.agent_cannot_publish")),
        _ => return Err(AppError::forbidden("price.role_required")),
    }
    let paid_until = match blank(asked.paid_until) {
        None => None,
        Some(typed) => {
            let date = chrono::NaiveDate::parse_from_str(&typed, "%Y-%m-%d")
                .map_err(|_| AppError::new("plan.bad_day").on_field("paid_until"))?;
            Some(date.format("%Y-%m-%d").to_string())
        }
    };
    let billing = xlarge_platform::prices::Billing {
        apps: asked.apps,
        bundles: asked.bundles,
        free_app: blank(asked.free_app),
        period: asked.period,
        paid_until,
        price_version: asked.price_version,
        country: blank(asked.country),
        currency: blank(asked.currency),
        grandfathered: false,
    };
    let manifests = modules::manifests()?;
    let present = facts(&manifests);
    let target = billed_modules(&billing, &present)?;
    let platform = ctx.platform().await?;
    if let Some(version) = billing.price_version
        && !xlarge_platform::prices::load_all(&platform)
            .await?
            .iter()
            .any(|list| list.version == version)
    {
        return Err(AppError::new("price.no_such_version").with("version", version));
    }
    if let Some(before) =
        xlarge_platform::prices::billing_of(&platform, ctx.tenant().as_str()).await?
    {
        ctx.remember(&before);
    }
    let who = format!("{} {}", ctx.principal().user, asked.role.trim());
    let kept =
        xlarge_platform::prices::keep_billing(&platform, ctx.tenant().as_str(), billing, &who)
            .await?;
    if let Some(existing) = xlarge_platform::plan::of(&platform, ctx.tenant().as_str()).await?
        && (existing.trial_ends.is_some()
            || existing.trial_started.is_some()
            || existing.grandfathered)
    {
        xlarge_platform::plan::keep_on(
            &platform,
            ctx.tenant().as_str(),
            xlarge_platform::plan::Draft::of(
                &existing.plan,
                existing.paid_until,
                existing.kept_app,
                false,
            ),
        )
        .await?;
    }
    if xlarge_platform::tenant::get(ctx.db(), ctx.tenant().as_str())
        .await?
        .state()?
        == xlarge_platform::tenant::State::Trial
    {
        xlarge_platform::tenant::set_state(
            ctx.db(),
            ctx.tenant().as_str(),
            xlarge_platform::tenant::State::Active,
        )
        .await?;
    }
    // Tables are the server's work: a schema file may carry a `DEFINE
    // SEQUENCE`, which the workspace's own user is refused (spec 154).
    let handle = ctx.db().tenant_as_server(ctx.tenant()).await?;
    settle(&platform, &handle, ctx.tenant().as_str(), &target).await?;
    let today = ctx.today().to_string();
    let mut noted = kept.apps.clone();
    if let Some(free) = &kept.free_app
        && !noted.iter().any(|app| app == free)
    {
        noted.push(free.clone());
    }
    for bundle in &kept.bundles {
        if let Some(covered) = xlarge_catalog::apps::bundle_apps(bundle) {
            for app in covered {
                if !noted.iter().any(|known| known == &app) {
                    noted.push(app);
                }
            }
        }
    }
    for app in &noted {
        xlarge_platform::prices::note_app(&platform, ctx.tenant().as_str(), app, &today).await?;
    }
    let mut value =
        serde_json::to_value(&kept).map_err(|_| AppError::internal("price.not_written"))?;
    value["id"] = serde_json::json!(ctx.tenant().as_str());
    Ok(value)
}

/// Ask the team for a paid module (spec 084): a conversation with the team,
/// as the help bubble's Write to the team starts one (spec 036), saying which
/// module and in every language, as nobody knows which the team reads. The
/// operator grants it by hand until charging exists. Asked again while
/// the first waits, it answers the first and writes nothing.
pub(super) async fn ask_for(ctx: &Ctx, key: &str) -> Result<serde_json::Value> {
    let manifests = modules::manifests()?;
    let manifest = manifests
        .iter()
        .find(|m| m.key == key && !entitlement::is_platform(&m.key))
        .ok_or_else(|| AppError::not_found("workspace.no_such_module").with("module", key))?;
    if entitlement::is_held_back(key) {
        return Err(AppError::forbidden(NOT_OFFERED));
    }
    if !Free::of(ctx).await?.paid(manifest) {
        return Err(AppError::new("workspace.not_paid").with("module", key));
    }
    if ctx.workspace_has(key) {
        return Err(AppError::new("workspace.already_on").with("module", key));
    }
    if !team_here() {
        return Err(AppError::not_found("helper.no_team"));
    }
    let about = asking_about(key);
    if let Some(waiting) = xlarge_platform::support::mine(ctx.handle(), ctx.actor())
        .await?
        .into_iter()
        .find(|thread| thread.state == "open" && thread.screen.as_deref() == Some(about.as_str()))
    {
        return Ok(serde_json::json!({ "id": key, "thread": waiting.id }));
    }
    let mut said = Vec::new();
    for language in ["tr", "en", "de"] {
        let words = modules::dictionary(language)?;
        let say = |code: &str| words[code].as_str().unwrap_or(code).to_string();
        said.push(
            say("workspace.ask_text")
                .replace("{module}", &say(&name_of(manifest)))
                .replace("{workspace}", ctx.tenant().as_str()),
        );
    }
    let thread =
        xlarge_platform::support::write(ctx, &said.join("\n\n"), Some(&about), None).await?;
    Ok(serde_json::json!({ "id": key, "thread": thread }))
}

/// What the console gives (spec 085): a module the owner may not switch
/// here, which is a paid one on the hosted service or an enterprise one on an
/// enterprise build; never a free one, which is the owner's.
fn the_team_s<'a>(
    manifests: &'a [ModuleManifest],
    free: &Free,
    key: &str,
) -> Result<&'a ModuleManifest> {
    let manifest = manifests
        .iter()
        .find(|m| m.key == key && !entitlement::is_platform(&m.key))
        .ok_or_else(|| AppError::not_found("workspace.no_such_module").with("module", key))?;
    if free.gives(manifest) {
        return Err(AppError::new("workspace.free_here").with("module", key));
    }
    Ok(manifest)
}

/// The console gives a module (spec 085), with the free ones it needs and the
/// paid ones named beside it, until a day or for good, and answers the
/// owner's conversation when it names one. Only a console account gives:
/// the owner holds the permission and is refused here.
pub(super) async fn give(ctx: &Ctx, asked: Giving) -> Result<serde_json::Value> {
    when_a_plan_decides(ctx).await?;
    if ctx.principal().kind != "console" {
        return Err(AppError::forbidden("workspace.not_yours_to_give"));
    }
    let manifests = modules::manifests()?;
    let free = Free::of(ctx).await?;
    let mut wanted = vec![asked.id.clone()];
    for also in &asked.also {
        if !wanted.contains(also) {
            wanted.push(also.clone());
        }
    }
    for key in &wanted {
        the_team_s(&manifests, &free, key)?;
    }
    // What they need: the free ones come with them, a paid one only when it
    // was named, and one on already or held back by this server stays as it is.
    let mut needed: Vec<String> = Vec::new();
    let mut looked = BTreeSet::new();
    let mut ahead: Vec<(String, String)> = wanted
        .iter()
        .map(|key| (key.clone(), key.clone()))
        .collect();
    while let Some((key, by)) = ahead.pop() {
        if !looked.insert(key.clone()) {
            continue;
        }
        let Some(manifest) = manifests.iter().find(|m| m.key == key) else {
            continue;
        };
        if !wanted.contains(&key) {
            if ctx.workspace_has(&key) || entitlement::is_held_back(&key) {
                continue;
            }
            if !free.gives(manifest) {
                return Err(AppError::new("workspace.needs_paid")
                    .with("module", by)
                    .with("needs", key));
            }
            needed.push(key.clone());
        }
        for dependency in &manifest.depends_on {
            ahead.push((dependency.clone(), key.clone()));
        }
    }
    let until = match asked
        .until
        .as_deref()
        .map(str::trim)
        .filter(|day| !day.is_empty())
    {
        None => None,
        Some(typed) => {
            let date = chrono::NaiveDate::parse_from_str(typed, "%Y-%m-%d")
                .map_err(|_| AppError::new("workspace.until_past").on_field("until"))?;
            let day = xlarge_platform::clock::LocalDay {
                date,
                timezone: ctx.timezone().to_string(),
            };
            if day.is_before(&ctx.today()) {
                return Err(AppError::new("workspace.until_past").on_field("until"));
            }
            Some(day)
        }
    };
    let note = asked
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .map_or_else(
            || "given by the team".to_string(),
            |note| note.chars().take(200).collect(),
        );
    let mut all: Vec<String> = manifests
        .iter()
        .filter(|m| wanted.contains(&m.key) || needed.contains(&m.key))
        .map(|m| m.key.clone())
        .collect();
    all.dedup();
    let were_on: BTreeSet<String> = all
        .iter()
        .filter(|key| ctx.workspace_has(key))
        .cloned()
        .collect();
    let platform = ctx.platform().await?;
    let given = entitlement::give_in(
        &platform,
        ctx.tenant().as_str(),
        &all,
        &wanted,
        until
            .as_ref()
            .map(xlarge_platform::clock::LocalDay::ends_at),
        &note,
    )
    .await?;
    let handle = ctx.db().tenant_as_server(ctx.tenant()).await?;
    for key in given.iter().filter(|key| !were_on.contains(*key)) {
        modules::switched_on(&handle, key).await?;
    }
    if let Some(thread) = asked
        .thread
        .as_deref()
        .filter(|thread| !thread.trim().is_empty())
    {
        let manifest = the_team_s(&manifests, &free, &asked.id)?;
        let mut said = Vec::new();
        for language in ["tr", "en", "de"] {
            let words = modules::dictionary(language)?;
            let say = |code: &str| words[code].as_str().unwrap_or(code).to_string();
            let sentence = match &until {
                Some(day) => say("workspace.given_until_text")
                    .replace("{until}", &day.date.format("%Y-%m-%d").to_string()),
                None => say("workspace.given_text"),
            };
            said.push(
                sentence
                    .replace("{module}", &say(&name_of(manifest)))
                    .replace("{workspace}", ctx.tenant().as_str()),
            );
        }
        xlarge_platform::support::reply(ctx, thread.trim(), &said.join("\n\n")).await?;
    }
    Ok(serde_json::json!({
        "id": asked.id,
        "given": given,
        "until": until.map(|day| day.ends_at().to_rfc3339()),
    }))
}

/// The console takes a module back (spec 085): off, its row and its note kept,
/// refused while a module that is on needs it. Only a console account; and
/// only a module the owner may not switch, since a free one is theirs.
pub(super) async fn take_back(ctx: &Ctx, key: &str) -> Result<serde_json::Value> {
    when_a_plan_decides(ctx).await?;
    if ctx.principal().kind != "console" {
        return Err(AppError::forbidden("workspace.not_yours_to_give"));
    }
    let manifests = modules::manifests()?;
    let free = Free::of(ctx).await?;
    the_team_s(&manifests, &free, key)?;
    let platform = ctx.platform().await?;
    entitlement::switch_off_in(
        &platform,
        ctx.tenant().as_str(),
        key,
        &dependents(&manifests, key),
    )
    .await?;
    Ok(serde_json::json!({ "id": key, "takenBack": [key] }))
}

/// The kind of business a workspace was made as, if any (spec 085): what the
/// company door's list of sign-ups says.
pub async fn kind_of(handle: &Handle) -> Result<Option<String>> {
    let kinds: BTreeSet<String> = kinds()?.into_iter().map(|kind| kind.key).collect();
    Ok(remembered(handle)
        .await?
        .into_iter()
        .map(|preset| preset.key)
        .find(|key| kinds.contains(key)))
}
