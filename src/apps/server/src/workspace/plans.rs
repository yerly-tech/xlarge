//! Plans and billing as a workspace begins: the free plan, the trial, the price list.

use super::*;

/// Whether a plan, settled or still keeping what the workspace uses, decides
/// this workspace's modules. The command line asks, before it grants one.
pub async fn has_a_plan(db: &Db, tenant: &str) -> Result<bool> {
    Ok(xlarge_platform::plan::of(&db.platform().await?, tenant)
        .await?
        .is_some())
}

/// A plan decides the modules. The owner's switches and the console's
/// module-by-module give are refused, before the free-list checks.
pub(super) async fn when_a_plan_decides(ctx: &Ctx) -> Result<()> {
    if xlarge_platform::plan::of(&ctx.platform().await?, ctx.tenant().as_str())
        .await?
        .is_some()
    {
        return Err(AppError::forbidden("workspace.plan_decides"));
    }
    Ok(())
}

pub(crate) fn facts(manifests: &[ModuleManifest]) -> Vec<xlarge_catalog::apps::ModuleFact> {
    manifests
        .iter()
        .filter(|manifest| !entitlement::is_platform(&manifest.key))
        .map(|manifest| xlarge_catalog::apps::ModuleFact {
            key: manifest.key.clone(),
            community: manifest.edition == Edition::Community,
            depends_on: manifest.depends_on.clone(),
        })
        .collect()
}

pub(super) fn refused(err: xlarge_catalog::apps::PlanSetError) -> AppError {
    match err {
        xlarge_catalog::apps::PlanSetError::Unknown => AppError::new("plan.unknown"),
        xlarge_catalog::apps::PlanSetError::NoSuchApp => {
            AppError::new("plan.no_such_app").on_field("kept_app")
        }
        xlarge_catalog::apps::PlanSetError::NotAFreeApp => {
            AppError::new("plan.not_a_free_app").on_field("kept_app")
        }
        xlarge_catalog::apps::PlanSetError::KeptAppOnlyOnFree => {
            AppError::new("plan.kept_app_only_on_free").on_field("kept_app")
        }
        xlarge_catalog::apps::PlanSetError::NotInThisPlan => AppError::new("plan.not_in_this_plan"),
    }
}

pub(super) fn blank(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// What a plan, a trial or a billing covers here.
pub(crate) struct Covered {
    /// Everything it covers. What is outside this is not covered, so a plan
    /// may take it away.
    pub(crate) whole: BTreeSet<String>,
    /// What it gives now: the same, less what only a module that waits needs.
    pub(crate) now: BTreeSet<String>,
}

impl Covered {
    pub(crate) fn by(
        ask: impl Fn(&[xlarge_catalog::apps::ModuleFact]) -> Result<BTreeSet<String>>,
    ) -> Result<Self> {
        Self::while_waiting(entitlement::is_held_back, ask)
    }

    fn while_waiting(
        waits: impl Fn(&str) -> bool,
        ask: impl Fn(&[xlarge_catalog::apps::ModuleFact]) -> Result<BTreeSet<String>>,
    ) -> Result<Self> {
        let mut facts = facts(&modules::manifests()?);
        let whole = ask(&facts)?;
        for fact in facts.iter_mut().filter(|fact| waits(&fact.key)) {
            fact.depends_on.clear();
        }
        let now = ask(&facts)?;
        Ok(Self { whole, now })
    }
}

/// Turn on what a plan covers, in the build's own order, and open it to
/// writing. A module already on keeps its row.
pub(super) async fn turn_on_covered(
    platform: &xlarge_platform::db::Handle,
    handle: &Handle,
    tenant: &str,
    target: &BTreeSet<String>,
    note: &str,
) -> Result<Vec<String>> {
    let covered: Vec<String> = modules::manifests()?
        .into_iter()
        .map(|manifest| manifest.key)
        .filter(|key| target.contains(key))
        .collect();
    let switched = entitlement::switch_on_in(platform, tenant, &covered, note).await?;
    entitlement::clear_read_only_in(platform, tenant, &covered).await?;
    for key in &switched.wrote {
        modules::switched_on(handle, key).await?;
    }
    Ok(switched.wrote)
}

/// Turn on what the plan grants, and turn off what it does not.
pub(super) async fn settle(
    platform: &xlarge_platform::db::Handle,
    handle: &Handle,
    tenant: &str,
    target: &Covered,
) -> Result<()> {
    turn_on_covered(platform, handle, tenant, &target.now, "plan").await?;
    let over: Vec<String> = entitlement::list_in(platform, tenant)
        .await?
        .into_iter()
        .filter(|row| row.is_live() && !target.whole.contains(&row.module))
        .map(|row| row.module)
        .collect();
    entitlement::revoke_each_in(platform, tenant, &over).await?;
    Ok(())
}

/// Settle the plan for the modules this server held back until now, at the
/// first start that offers them. What covers one brings it, with what only it
/// needs; a row it already has stands as it was. A live one that nothing
/// covers any more is taken as the plan takes every other: read-only while
/// the owner still chooses what to keep after a trial, and switched off
/// otherwise, its note and its end date kept.
pub(super) async fn settle_offered(
    db: &Db,
    handle: &Handle,
    tenant: &str,
    plan: &xlarge_platform::plan::WorkspacePlan,
    offered: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let platform = db.platform().await?;
    let manifests = modules::manifests()?;
    let rows: BTreeMap<String, entitlement::Entitlement> = entitlement::list_in(&platform, tenant)
        .await?
        .into_iter()
        .map(|row| (row.module.clone(), row))
        .collect();
    let covered = covered_now(&platform, handle, tenant, plan, offered, &rows).await?;
    let live = |key: &String| rows.get(key).map(entitlement::Entitlement::is_live);

    let wants: Vec<String> = offered.intersection(&covered).cloned().collect();
    let (mut brings, _) = grants(&manifests, &wants, |m| {
        // A row that waited, and what a workspace had before plans, stand.
        let stands = offered.contains(&m.key) || plan.grandfathered;
        !stands || live(&m.key) != Some(false)
    });
    brings.retain(|key| !offered.contains(key) || live(key).is_none());
    let brings = brings.into_iter().collect();
    let brought = turn_on_covered(&platform, handle, tenant, &brings, "plan").await?;

    let over: Vec<String> = offered
        .difference(&covered)
        .filter(|key| live(key) == Some(true) && !plan.grandfathered)
        .cloned()
        .collect();
    let record = xlarge_platform::tenant::get(db, tenant).await?;
    if still_choosing(plan, &db.clock().today(&record.timezone).to_string()) {
        entitlement::mark_read_only(&platform, tenant, &over).await?;
    } else {
        entitlement::revoke_each_in(&platform, tenant, &over).await?;
    }
    Ok(brought)
}

/// What the workspace is covered for, the modules that waited included. Its
/// plan and its billing are both kept, and which of them was written last is
/// not; the one that stands is the one whose other modules are all in use.
/// Beside it, whatever a module in use needs.
async fn covered_now(
    platform: &Handle,
    handle: &Handle,
    tenant: &str,
    plan: &xlarge_platform::plan::WorkspacePlan,
    offered: &BTreeSet<String>,
    rows: &BTreeMap<String, entitlement::Entitlement>,
) -> Result<BTreeSet<String>> {
    let manifests = modules::manifests()?;
    let waits = |key: &str| offered.contains(key) || entitlement::is_held_back(key);
    let used: Vec<String> = rows
        .values()
        .filter(|row| row.is_live() && !row.read_only && !waits(&row.module))
        .map(|row| row.module.clone())
        .collect();
    let mut decided = Vec::new();
    if plan.grandfathered {
        // It keeps what it had, which its kind and its bundles gave it.
        for preset in remembered(handle).await? {
            decided.push(Covered {
                whole: given(&manifests, &preset.modules).into_iter().collect(),
                now: dependencies(&manifests, &preset.modules, |m| {
                    m.edition == Edition::Community && !waits(&m.key)
                })
                .into_iter()
                .collect(),
            });
        }
    } else {
        decided.push(Covered::while_waiting(waits, |facts| {
            xlarge_catalog::apps::modules_for(&plan.plan, plan.kept_app.as_deref(), facts)
                .map_err(refused)
        })?);
        if let Some(billing) = xlarge_platform::prices::billing_of(platform, tenant).await? {
            // One that names an app this build no longer has decides nothing.
            decided.extend(Covered::while_waiting(waits, |facts| {
                billed_modules(&billing, facts)
            }));
        }
    }
    let mut covered: BTreeSet<String> = dependencies(&manifests, &used, |_| true)
        .into_iter()
        .collect();
    for one in decided {
        if one.now.iter().all(|key| waits(key) || used.contains(key)) {
            covered.extend(one.whole);
        }
    }
    Ok(covered)
}

/// A new workspace on the hosted service: the free plan, the core only, and
/// the kind remembered without the modules the kind would have added.
pub async fn begin_on_free(
    db: &Db,
    handle: &Handle,
    tenant: &str,
    kind: Option<&str>,
) -> Result<()> {
    let target = Covered::by(|facts| {
        xlarge_catalog::apps::modules_for("ucretsiz", None, facts).map_err(refused)
    })?;
    let platform = db.platform().await?;
    xlarge_platform::plan::keep_on(
        &platform,
        tenant,
        xlarge_platform::plan::Draft::of("ucretsiz", None, None, false),
    )
    .await?;
    settle(&platform, handle, tenant, &target).await?;
    if let Some(key) = kind {
        let preset = kinds()?
            .into_iter()
            .find(|known| known.key == key)
            .ok_or_else(|| crate::kinds::no_such(key))?;
        remember(handle, "kind", &preset).await?;
    }
    Ok(())
}

/// A workspace's plan, copied once into what it pays (spec 146). A row that
/// is already there is left alone, and no entitlement is rewritten.
pub async fn migrate_billing(db: &Db) -> Result<usize> {
    let apps = xlarge_catalog::apps::catalog()
        .apps
        .iter()
        .map(|app| xlarge_platform::prices::AppFact {
            key: app.key.clone(),
            edition: app.edition.clone(),
        })
        .collect::<Vec<_>>();
    xlarge_platform::prices::migrate_plans(db, &apps).await
}

/// The opening price list, on a hosted database that has none (spec 146).
/// A server of one's own is left without one. A list already there, draft
/// or published, is not replaced. First, on every boot, a list an earlier
/// build wrote prices the import app under the key it has now, in every
/// version, so it is never quoted at 0.
pub async fn seed_prices(db: &Db, hosted: bool) -> Result<bool> {
    xlarge_module_erp_import::move_earlier_prices(&db.platform().await?).await?;
    if !hosted {
        return Ok(false);
    }
    let catalog = xlarge_catalog::apps::catalog();
    let apps = catalog
        .apps
        .iter()
        .map(|app| xlarge_platform::prices::AppFact {
            key: app.key.clone(),
            edition: app.edition.clone(),
        })
        .collect::<Vec<_>>();
    let known = xlarge_platform::prices::Known {
        apps: apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    let platform = db.platform().await?;
    xlarge_platform::prices::seed_opening(&platform, &apps, &known).await
}

/// The browser walk's workspace, so the subscription screen can show the
/// pay forms. Only when a list is already published, and only when this
/// workspace has no billing yet. Entitlements are not rewritten.
pub async fn plant_walk_billing(db: &Db, tenant: &str) -> Result<()> {
    let platform = db.platform().await?;
    if xlarge_platform::prices::billing_of(&platform, tenant)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let lists = xlarge_platform::prices::load_all(&platform).await?;
    let Some(list) = lists.iter().find(|list| list.state == "published") else {
        return Ok(());
    };
    xlarge_platform::prices::keep_billing(
        &platform,
        tenant,
        xlarge_platform::prices::Billing {
            apps: Vec::new(),
            bundles: vec![xlarge_catalog::apps::LABORATORY_PRO.to_string()],
            free_app: None,
            period: "month".into(),
            paid_until: Some("2027-12-31".into()),
            price_version: Some(list.version),
            country: Some("TR".into()),
            currency: Some("TRY".into()),
            grandfathered: false,
        },
        "walk",
    )
    .await?;
    Ok(())
}

/// The apps a sign-up asked for, checked against the plan the trial will be.
///
/// `given` absent keeps the kind's first ten apps, or the core only when
/// there is no kind. `given` present and empty is the core only, even when
/// a kind was named. A present list is those apps. An app the catalog does
/// not have, or the trial's plan does not include, is refused here, before
/// a code is kept.
pub(crate) fn trial_selection(kind: Option<&str>, given: Option<&[String]>) -> Result<Vec<String>> {
    let mut apps = Vec::new();
    if let Some(given) = given {
        for key in given {
            let key = key.trim();
            if !key.is_empty() && !apps.iter().any(|known: &String| known == key) {
                apps.push(key.to_string());
            }
        }
    } else if let Some(key) = kind {
        let preset = kinds()?.into_iter().find(|known| known.key == key);
        if let Some(preset) = preset {
            apps = xlarge_catalog::apps::apps_in_order(&preset.modules);
        }
    }
    if apps.len() > xlarge_catalog::apps::AT_THE_START {
        return Err(AppError::new("sign_up.too_many_apps").on_field("apps"));
    }
    let plan = xlarge_platform::plan::trial_plan(kind, has_enterprise());
    let manifests = modules::manifests()?;
    xlarge_catalog::apps::modules_of(plan, &apps, &facts(&manifests)).map_err(|err| match err {
        xlarge_catalog::apps::PlanSetError::NoSuchApp => {
            AppError::new("sign_up.no_such_app").on_field("apps")
        }
        _ => AppError::new("sign_up.not_in_this_plan").on_field("apps"),
    })?;
    Ok(apps)
}

/// A sign-up's workspace: the trial plan, for the configured number of days,
/// with the apps the visitor chose turned on first. A kind whose trial takes
/// enterprise (`OwnKind::trial_takes_enterprise`), on a build that carries
/// enterprise, also turns on every enterprise app this build has, so it can
/// use them before it buys (spec 145). The ten-app cap
/// is the visitor's and is not applied again here. Those same chosen apps are
/// what the workspace pays, in the currency of the form's language, so
/// Abonelik can show them from the published list. The enterprise apps are
/// not added to that bill. The browser does not send a price. Users are
/// unlimited.
pub async fn begin_on_trial(
    db: &Db,
    handle: &Handle,
    tenant: &str,
    kind: Option<&str>,
    apps: &[String],
    language: &str,
) -> Result<()> {
    let name = xlarge_platform::plan::trial_plan(kind, has_enterprise());
    let manifests = modules::manifests()?;
    let turned_on = apps_the_trial_turns_on(kind, apps, &manifests);
    let target = Covered::by(|facts| {
        xlarge_catalog::apps::modules_of(name, &turned_on, facts).map_err(refused)
    })?;
    let record = xlarge_platform::tenant::get(db, tenant).await?;
    let started = db.clock().today(&record.timezone).to_string();
    let ends =
        xlarge_platform::plan::add_days(&started, i64::from(xlarge_platform::plan::trial_days()))
            .ok_or_else(|| AppError::internal("plan.not_written"))?;
    let language = xlarge_platform::plan::normalize_language(Some(language));
    let platform = db.platform().await?;
    xlarge_platform::plan::keep_on(
        &platform,
        tenant,
        xlarge_platform::plan::Draft {
            plan: name.into(),
            paid_until: None,
            kept_app: None,
            grandfathered: false,
            trial_started: Some(started.clone()),
            trial_ends: Some(ends),
            language: Some(language.clone()),
            readonly_until: None,
            warned_23: false,
            warned_28: false,
        },
    )
    .await?;
    settle(&platform, handle, tenant, &target).await?;
    if let Some(key) = kind {
        let preset = kinds()?
            .into_iter()
            .find(|known| known.key == key)
            .ok_or_else(|| crate::kinds::no_such(key))?;
        remember(handle, "kind", &preset).await?;
    }
    // The subscription screen reads billing, not the ticks. The published
    // list is named when one exists; with none, the month is zero and the
    // apps are the ones the visitor chose. Enterprise apps a kind's trial
    // takes are on for the trial and are not on this bill.
    let country = country_for(&language);
    let currency = xlarge_platform::prices::Currency::of_country(country);
    let published = xlarge_platform::prices::published(&platform).await?;
    xlarge_platform::prices::keep_billing(
        &platform,
        tenant,
        xlarge_platform::prices::Billing {
            apps: apps.to_vec(),
            bundles: Vec::new(),
            free_app: None,
            period: "month".into(),
            paid_until: None,
            price_version: published.map(|list| list.version),
            country: Some(country.to_string()),
            currency: Some(currency.code().to_string()),
            grandfathered: false,
        },
        "sign-up",
    )
    .await?;
    for app in apps {
        xlarge_platform::prices::note_app(&platform, tenant, app, &started).await?;
    }
    Ok(())
}

/// The visitor's apps, and, for a kind whose trial takes enterprise on a build
/// that carries it,
/// every enterprise app that build actually has. An app whose modules are
/// not in this build is left out: naming it would refuse the whole trial.
fn apps_the_trial_turns_on(
    kind: Option<&str>,
    apps: &[String],
    manifests: &[ModuleManifest],
) -> Vec<String> {
    let mut turned_on = apps.to_vec();
    let takes = kind
        .and_then(crate::kinds::own)
        .is_some_and(|own| own.trial_takes_enterprise());
    if !takes || !has_enterprise() {
        return turned_on;
    }
    let present: BTreeSet<&str> = manifests
        .iter()
        .map(|manifest| manifest.key.as_str())
        .collect();
    for app in &xlarge_catalog::apps::catalog().apps {
        if app.edition == "community" {
            continue;
        }
        if !app
            .modules
            .iter()
            .any(|module| present.contains(module.as_str()))
        {
            continue;
        }
        if !turned_on.iter().any(|known| known == &app.key) {
            turned_on.push(app.key.clone());
        }
    }
    turned_on
}

/// The billing country of the form's language (spec 173). Turkish is
/// Turkey, German is Germany, and English is the United States: the same
/// split the try form uses when it reads the published list.
fn country_for(language: &str) -> &'static str {
    match language {
        "de" => "DE",
        "en" => "US",
        _ => "TR",
    }
}
