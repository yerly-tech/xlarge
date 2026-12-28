//! The kinds of business and the bundles a workspace is given, the front page's offers, and the modules a build brings.

use super::*;
use xlarge_door::restore::GrantReport;
use xlarge_platform::tenant::Origin;

/// The kinds of business a workspace may be made as: those this build brings
/// with its own code (the kind registry, spec 207 step 1.2), then the fifteen
/// the presets declare.
pub fn kinds() -> Result<Vec<Preset>> {
    let mut kinds = crate::kinds::all()
        .iter()
        .map(|own| own.preset())
        .collect::<Result<Vec<_>>>()?;
    kinds.extend(xlarge_vertical_presets::kinds()?);
    Ok(kinds)
}

/// The bundles an owner may switch on: the core's, with what the kinds this
/// build brings add to them, or bring of their own (spec 207 step 2.2). A
/// bundle the core declares keeps its place; one a vertical brings follows.
pub fn bundles() -> Result<Vec<Preset>> {
    let mut added = Vec::new();
    for own in crate::kinds::all() {
        added.extend(own.bundles()?);
    }
    Ok(xlarge_vertical_presets::merged(
        xlarge_vertical_presets::bundles()?,
        added,
    ))
}

/// The note a workspace keeps once made as this kind or given this bundle: a
/// kind the build brings keeps its own, which a workspace made before kinds
/// existed carries too.
pub(super) fn note_of(what: &str, key: &str) -> String {
    match crate::kinds::own(key).filter(|_| what == "kind") {
        Some(own) => own.sown().to_string(),
        None => xlarge_vertical_presets::noted(what, key),
    }
}

/// One kind as the front page draws it (spec 145): its
/// button, its sentence, its highlights, and the apps its modules belong to.
/// An app still to come is left out, never marked coming.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontOffer {
    pub key: String,
    /// A dictionary code: the one a kind the build brings names itself, and
    /// `demo.action.open.<kind>` otherwise.
    pub button: String,
    /// A dictionary code, `demo.page.lead.<kind>`.
    pub lead: String,
    pub highlights: Vec<FrontHighlight>,
    /// The kind's apps, the kind's own one first. Never a list kept in the
    /// client.
    pub apps: Vec<FrontApp>,
}

/// One highlight card: an icon the client draws, and two dictionary codes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontHighlight {
    pub icon: String,
    pub title: String,
    pub sub: String,
}

/// One app on the "today" list: its key, the dictionary code of its name
/// (`app.<key>.name`), and the icon the catalog gives it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontApp {
    pub key: String,
    pub name: String,
    pub icon: String,
}

/// What the front page offers for every kind, the build's own kinds first. The list
/// is the kind's apps (spec 145): each community app this build carries that
/// the kind's own modules belong to, once, in the order those modules are
/// written, and the kind's own app moved to the front.
pub fn front_offers() -> Result<Vec<FrontOffer>> {
    let manifests = modules::manifests()?;
    let presets = kinds()?;
    let mut offers = Vec::new();
    for preset in &presets {
        let mut apps = apps_of_kind(&preset.modules, &manifests);
        lead_with_the_kind(&preset.key, &mut apps, &presets);
        let kind = preset.key.clone();
        offers.push(FrontOffer {
            key: kind.clone(),
            button: button_of(&kind),
            lead: format!("demo.page.lead.{kind}"),
            highlights: highlights_of(&kind),
            apps,
        });
    }
    Ok(offers)
}

/// The community apps the kind's own modules belong to, in the order those
/// modules are written. The core is not an app. A module this build does not
/// carry, and an enterprise app, are left out: the button opens a demo, and
/// the demo is given the community modules (the company's decision).
fn apps_of_kind(modules: &[String], manifests: &[ModuleManifest]) -> Vec<FrontApp> {
    let present: BTreeSet<&str> = manifests
        .iter()
        .filter(|manifest| manifest.edition == Edition::Community)
        .map(|manifest| manifest.key.as_str())
        .collect();
    let catalog = xlarge_catalog::apps::catalog();
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for module in modules {
        if !present.contains(module.as_str()) {
            continue;
        }
        let Some(key) = xlarge_catalog::apps::app_of(module) else {
            continue;
        };
        if !seen.insert(key) {
            continue;
        }
        let Some(app) = catalog.apps.iter().find(|app| app.key == key) else {
            continue;
        };
        if app.edition != "community" {
            continue;
        }
        let icon = if xlarge_catalog::icon::ALL.contains(&app.icon.as_str()) {
            app.icon.clone()
        } else {
            "circle".to_string()
        };
        rows.push(FrontApp {
            key: app.key.clone(),
            name: format!("app.{}.name", app.key),
            icon,
        });
    }
    rows
}

/// The app this kind is, put first, when it is plainly this kind's and not
/// everybody's.
///
/// Counted by how many kinds name one of the app's modules. Fewer than half
/// the kinds, and it leads the list. A tie prefers the app the kind is named
/// for (`services` and `service`), then the one the kind's modules name
/// first. A general business, whose apps are everybody's, keeps the order
/// its modules were written in. A café therefore opens on the till, a
/// service desk on service, and a laboratory on the laboratory.
fn lead_with_the_kind(kind: &str, apps: &mut Vec<FrontApp>, kinds: &[Preset]) {
    if apps.len() < 2 || kinds.is_empty() {
        return;
    }
    let half = kinds.len() / 2;
    let named_by = |key: &str| -> usize {
        kinds
            .iter()
            .filter(|known| {
                known
                    .modules
                    .iter()
                    .any(|module| xlarge_catalog::apps::app_of(module) == Some(key))
            })
            .count()
    };
    // 0 when the app is the kind's own name, 1 when one name starts the
    // other, 2 otherwise.
    let near = |app: &str| -> u8 {
        if kind == app {
            0
        } else if kind.starts_with(app) || app.starts_with(kind) {
            1
        } else {
            2
        }
    };
    let mut best: Option<(usize, u8, usize)> = None;
    for (index, app) in apps.iter().enumerate() {
        let rank = (named_by(&app.key), near(&app.key), index);
        if best.is_none_or(|best_rank| rank < best_rank) {
            best = Some(rank);
        }
    }
    let Some((score, _, index)) = best else {
        return;
    };
    if score < half && index > 0 {
        let app = apps.remove(index);
        apps.insert(0, app);
    }
}

/// The button's dictionary code. A kind the build brings names its own. A
/// kind whose name is not a place one opens says "open my demo".
fn button_of(kind: &str) -> String {
    if let Some(own) = crate::kinds::own(kind) {
        return own.button();
    }
    match kind {
        "manufacturing" | "wholesale" | "services" | "field_service" | "construction"
        | "consulting" | "software" => "demo.action.open.demo".to_string(),
        other => format!("demo.action.open.{other}"),
    }
}

/// Four cards, the same shape for every kind so the page does not jump: what
/// the kind is, the day's work, the record, and the one platform.
fn highlights_of(kind: &str) -> Vec<FrontHighlight> {
    vec![
        FrontHighlight {
            icon: mark_of(kind).to_string(),
            title: format!("demo.page.highlight.{kind}"),
            sub: format!("demo.page.highlight.{kind}.sub"),
        },
        FrontHighlight {
            icon: "check-circle".to_string(),
            title: format!("demo.page.highlight.{kind}.day"),
            sub: format!("demo.page.highlight.{kind}.day.sub"),
        },
        FrontHighlight {
            icon: "history".to_string(),
            title: "demo.page.highlight.trail".to_string(),
            sub: "demo.page.highlight.trail.sub".to_string(),
        },
        FrontHighlight {
            icon: "layers".to_string(),
            title: "demo.page.highlight.one".to_string(),
            sub: "demo.page.highlight.one.sub".to_string(),
        },
    ]
}

/// The picture beside a kind's first highlight, one the client draws.
fn mark_of(kind: &str) -> &'static str {
    if let Some(own) = crate::kinds::own(kind) {
        return own.mark();
    }
    match kind {
        "manufacturing" => "layers",
        "retail" | "grocery" => "package",
        "cafe" | "restaurant" => "star",
        "pharmacy" => "droplet",
        "hairdresser" => "scissors",
        "wholesale" => "warehouse",
        "services" | "consulting" => "briefcase",
        "field_service" | "workshop" => "wrench",
        "construction" => "building",
        "software" => "cpu",
        _ => "house",
    }
}

/// A module of the own group of a kind the build brings: given to no
/// workspace whose kind does not name it, and to none made as no kind at all.
pub(super) fn a_vertical_s(manifest: &ModuleManifest) -> bool {
    crate::kinds::in_an_own_group(&manifest.group)
}

/// What a workspace is given for these wants: every community module of the
/// build they name, and everything those depend on, in the build's order —
/// the order a workspace takes them in. A module still to come is not here
/// yet; it is given when a build brings it (`arrivals`).
pub fn given(manifests: &[ModuleManifest], wants: &[String]) -> Vec<String> {
    dependencies(manifests, wants, |m| m.edition == Edition::Community)
}

fn dependencies(
    manifests: &[ModuleManifest],
    wants: &[String],
    allowed: impl Fn(&ModuleManifest) -> bool,
) -> Vec<String> {
    let mut needed: Vec<String> = wants.to_vec();
    let mut chosen = BTreeSet::new();
    while let Some(key) = needed.pop() {
        let Some(manifest) = manifests.iter().find(|m| m.key == key) else {
            continue;
        };
        if !allowed(manifest) || !chosen.insert(key) {
            continue;
        }
        needed.extend(manifest.depends_on.iter().cloned());
    }
    manifests
        .iter()
        .filter(|m| chosen.contains(&m.key))
        .map(|m| m.key.clone())
        .collect()
}

/// What a workspace made as no kind at all is given: every community module
/// but the verticals' own, as before there were kinds.
pub(super) fn given_to_no_kind(manifests: &[ModuleManifest]) -> Vec<String> {
    manifests
        .iter()
        .filter(|m| m.edition == Edition::Community && !a_vertical_s(m))
        .map(|m| m.key.clone())
        .collect()
}

/// The modules of the build that depend on this one.
pub(crate) fn dependents(manifests: &[ModuleManifest], key: &str) -> Vec<String> {
    manifests
        .iter()
        .filter(|m| m.depends_on.iter().any(|d| d == key))
        .map(|m| m.key.clone())
        .collect()
}

/// The kinds and bundles a workspace remembers being given, in its own
/// database: a kind the build brings by what it sowed (`note_of`).
pub(super) async fn remembered(handle: &Handle) -> Result<Vec<Preset>> {
    let mut found = Vec::new();
    for kind in kinds()? {
        if seed::already(handle, &note_of("kind", &kind.key)).await? {
            found.push(kind);
        }
    }
    for bundle in bundles()? {
        if seed::already(
            handle,
            &xlarge_vertical_presets::noted("bundle", &bundle.key),
        )
        .await?
        {
            found.push(bundle);
        }
    }
    Ok(found)
}

/// Remember that a workspace was made as a kind, or given a bundle, so a
/// restore gives it the same and a module still to come reaches it.
pub(super) async fn remember(handle: &Handle, what: &str, preset: &Preset) -> Result<()> {
    // A kind the build brings sows its own starting rows, and remembers
    // itself by them.
    if what == "kind"
        && let Some(own) = crate::kinds::own(&preset.key)
    {
        return own.sow(handle).await;
    }
    seed::once(
        handle,
        &xlarge_vertical_presets::noted(what, &preset.key),
        || async { Ok(0) },
    )
    .await?;
    Ok(())
}

/// Give a workspace what its kind wants, or every community module but the
/// verticals' own where it is no kind, and say which enterprise modules were
/// not granted. The kind asked for, and any the workspace remembers: a
/// workspace restored from its takeout is still the kind it was.
pub async fn grant_kinds(
    db: &Db,
    handle: &Handle,
    tenant: &str,
    kind: Option<&str>,
) -> Result<Vec<String>> {
    Ok(grant_modules(db, handle, tenant, kind, None)
        .await?
        .not_granted)
}

/// Restore the owner's choices and let startup handle new preset modules.
pub(crate) async fn grant_modules(
    db: &Db,
    handle: &Handle,
    tenant: &str,
    kind: Option<&str>,
    origin: Option<&Origin>,
) -> Result<GrantReport> {
    let manifests = modules::manifests()?;
    let free = Free::on(db).await?;
    let mut chosen = remembered(handle).await?;
    if let Some(key) = kind {
        let asked = kinds()?
            .into_iter()
            .find(|known| known.key == key)
            .ok_or_else(|| crate::kinds::no_such(key))?;
        if !chosen.iter().any(|known| known.key == asked.key) {
            chosen.push(asked);
        }
    }
    // Only a kind installed by the running binary can extend the community
    // set. A bundle, owner selection or takeout note cannot do that.
    let mut sources = BTreeMap::new();
    if !crate::kinds::all().is_empty()
        && free.0.is_none()
        && !xlarge_platform::plan::on()
        && !has_a_plan(db, tenant).await?
    {
        for own in crate::kinds::all() {
            let preset = own.preset()?;
            if kind == Some(&preset.key) || seed::already(handle, own.sown()).await? {
                for module in dependencies(&manifests, &preset.modules, |_| true) {
                    sources.insert(module, format!("kind:{}", preset.key));
                }
            }
        }
    }
    let wants = if chosen.is_empty() {
        given_to_no_kind(&manifests)
    } else {
        chosen.into_iter().flat_map(|p| p.modules).collect()
    };
    let (wanted, report) = match origin {
        Some(origin) => restore_grants(&manifests, &free, &sources, &wants, origin),
        None => (
            dependencies(&manifests, &wants, |m| {
                free.gives(m) || sources.contains_key(&m.key)
            }),
            GrantReport::default(),
        ),
    };
    // Keep a row for each refusal too. A later boot must not mistake a
    // blocked dependent for a newly arrived preset module.
    for manifest in &manifests {
        let key = &manifest.key;
        if !wanted.contains(key)
            && (origin.is_some_and(|o| o.switched_off.contains(key))
                || report.not_granted.contains(key))
        {
            entitlement::restore_disabled(db, tenant, key, origin.and_then(|o| o.grants.get(key)))
                .await?;
        }
    }
    let mut read_only = Vec::new();
    for key in &wanted {
        // The destination has already decided. A note cannot authorize a grant.
        let saved = origin.and_then(|o| o.grants.get(key));
        let note = match saved {
            Some(grant) => grant.note.clone(),
            None => Some(
                sources
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| "community edition".into()),
            ),
        };
        entitlement::grant(db, tenant, key, note, saved.and_then(|g| g.until)).await?;
        if saved.is_some_and(|g| g.read_only) {
            read_only.push(key.clone());
        }
        // Tables and starting data, once ever. On a restore this writes
        // nothing: `_seeded` is a table in the workspace's own database, so a
        // takeout carries the workspace's own answer about what it has
        // already been given.
        modules::enable(handle, key).await?;
    }
    if !read_only.is_empty() {
        entitlement::mark_read_only(&db.platform().await?, tenant, &read_only).await?;
    }
    // What a workspace of its kind starts with, once ever, after its modules
    // are there to make it; and the kind remembered.
    if let Some(key) = kind {
        let preset = kinds()?
            .into_iter()
            .find(|known| known.key == key)
            .ok_or_else(|| crate::kinds::no_such(key))?;
        remember(handle, "kind", &preset).await?;
    }
    Ok(report)
}

/// An owner switch is a choice about a root. A term or a destination
/// restriction applies even when the module is needed by another one.
fn restore_grants(
    manifests: &[ModuleManifest],
    free: &Free,
    sources: &BTreeMap<String, String>,
    wants: &[String],
    origin: &Origin,
) -> (Vec<String>, GrantReport) {
    let now = chrono::Utc::now();
    let expired: BTreeSet<_> = origin
        .grants
        .iter()
        .filter(|(_, grant)| grant.until.is_some_and(|until| until <= now))
        .map(|(key, _)| key.clone())
        .collect();
    let roots: Vec<_> = origin
        .switched_on
        .as_deref()
        .unwrap_or(wants)
        .iter()
        .filter(|key| !origin.switched_off.contains(key))
        .cloned()
        .collect();
    // A hold is read with the grant (`entitlement::live`), so a grant the source
    // had is written under it, with its terms. A list that leaves the module
    // out, as older takeouts did, says nothing of its terms: nothing is written,
    // and the module arrives on the day the server offers it.
    let had = |key: &String| {
        origin
            .switched_on
            .as_ref()
            .is_none_or(|on| on.contains(key))
    };
    let (wanted, mut report) = grants(manifests, &roots, |m| {
        (!entitlement::is_held_back(&m.key) || had(&m.key))
            && !expired.contains(&m.key)
            && (free.gives(m) || sources.contains_key(&m.key))
    });
    report
        .not_granted
        .retain(|key| !entitlement::is_held_back(key) || had(key));
    // A term that ended before export is already in switchedOff. Report
    // and preserve it just like one that ended on the way here.
    report.not_granted.extend(expired.iter().cloned());
    // Written, and still not to be used on this server.
    report.not_granted.extend(
        wanted
            .iter()
            .filter(|key| entitlement::is_held_back(key))
            .cloned(),
    );
    report.not_granted.sort();
    report.not_granted.dedup();
    report.expired = expired.into_iter().collect();
    report.required = wanted
        .iter()
        .filter(|key| origin.switched_off.contains(key) || !had(key))
        .cloned()
        .collect();
    (wanted, report)
}

/// Walk from each requested module down to the first unavailable dependency.
/// Propagate refusals back up using the same dependents as owner, console and
/// operator revocations. Only surviving roots can bring dependencies with them.
/// A module this server holds back is not a missing dependency: it can be
/// refused itself, and refuses none of those that need it.
pub(super) fn grants(
    manifests: &[ModuleManifest],
    roots: &[String],
    allowed: impl Fn(&ModuleManifest) -> bool,
) -> (Vec<String>, GrantReport) {
    let mut visited = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    let mut pending = roots.to_vec();
    while let Some(key) = pending.pop() {
        if !visited.insert(key.clone()) {
            continue;
        }
        match manifests.iter().find(|m| m.key == key) {
            Some(m) if allowed(m) => pending.extend(m.depends_on.iter().cloned()),
            _ => {
                blocked.insert(key);
            }
        }
    }
    // Record one direct cause on a shortest path to a refusal. Even in a
    // cycle, following the reported causes always ends at the unavailable module.
    let mut blocked_by = BTreeMap::new();
    let missing = |key: &String| !entitlement::is_held_back(key);
    let mut queue: std::collections::VecDeque<_> =
        blocked.iter().filter(|key| missing(key)).cloned().collect();
    while let Some(key) = queue.pop_front() {
        for parent in dependents(manifests, &key) {
            if visited.contains(&parent) && blocked.insert(parent.clone()) {
                blocked_by.insert(parent.clone(), key.clone());
                if missing(&parent) {
                    queue.push_back(parent);
                }
            }
        }
    }
    let wanted = dependencies(manifests, roots, |m| !blocked.contains(&m.key));
    (
        wanted,
        GrantReport {
            not_granted: blocked.into_iter().collect(),
            blocked_by,
            ..GrantReport::default()
        },
    )
}

/// A module a workspace's kind or bundles wanted, which this build is the
/// first to carry: given at boot, with its tables and starting rows (spec
/// 081). Only a module the workspace has no row for at all — one its owner
/// switched off has a row, and stays off. A workspace of no kind is given
/// only what a module it has needs, such as one the server held back until
/// now: a build that ships a module does not hand it to every customer who
/// already had a login.
pub async fn arrivals(db: &Db, handle: &Handle, tenant: &str) -> Result<Vec<String>> {
    // A renamed module's grant moves to its key now before the grants are
    // read: otherwise it reads as a module this build is the first to carry.
    modules::move_renamed_grants(db, tenant).await?;
    // A plan, including one that still keeps what the workspace uses, decides
    // the modules. A server of one's own has no row and is unchanged.
    if xlarge_platform::plan::of(&db.platform().await?, tenant)
        .await?
        .is_some()
    {
        return Ok(Vec::new());
    }
    let chosen = remembered(handle).await?;
    let manifests = modules::manifests()?;
    let free = Free::on(db).await?;
    let wants: Vec<String> = chosen.iter().flat_map(|p| p.modules.clone()).collect();
    let switched = switch_arrivals(db, tenant, &manifests, &free, &wants).await?;
    for key in &switched {
        modules::enable(handle, key).await?;
    }
    if !switched.is_empty() {
        tracing::info!(tenant, ?switched, "modules arrived with this build");
    }
    Ok(switched)
}

pub(super) async fn switch_arrivals(
    db: &Db,
    tenant: &str,
    manifests: &[ModuleManifest],
    free: &Free,
    wants: &[String],
) -> Result<Vec<String>> {
    let rows: BTreeMap<_, _> = entitlement::list(db, tenant)
        .await?
        .into_iter()
        .map(|row| (row.module.clone(), row.is_live()))
        .collect();
    let live = rows.iter().filter(|(_, live)| **live).map(|(key, _)| key);
    let wants: Vec<String> = wants.iter().chain(live).cloned().collect();
    let new: Vec<String> = free
        .keep(manifests, given(manifests, &wants))
        .into_iter()
        .filter(|key| !rows.contains_key(key))
        .collect();
    if new.is_empty() {
        return Ok(new);
    }
    // Existing rows keep their terms and switches. A new module can use
    // another arrival only if its whole dependency chain is available.
    let (wanted, report) = grants(manifests, &new, |m| {
        !entitlement::is_held_back(&m.key)
            && (new.contains(&m.key) || rows.get(&m.key) == Some(&true))
    });
    for module in &report.not_granted {
        // A hold is the server's and ends one day, so it leaves no row: every
        // start looks again, and the one that offers the module brings it.
        if new.contains(module) && !entitlement::is_held_back(module) {
            entitlement::restore_disabled(db, tenant, module, None).await?;
            tracing::warn!(tenant, module, blocked_by = ?report.blocked_by.get(module), "new module could not be granted");
        }
    }
    let arrivals: Vec<_> = wanted.into_iter().filter(|key| new.contains(key)).collect();
    if arrivals.is_empty() {
        return Ok(arrivals);
    }
    entitlement::switch_on_in(&db.platform().await?, tenant, &arrivals, ARRIVED).await
}
