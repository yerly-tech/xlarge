//! What a client needs to draw a product around a screen.
//!
//! One call answers everything the shell is: who is signed in, which workspace
//! this is and how it writes its dates and its money, what is in the menu, and
//! what a person may ask for by name. All of it is filtered to the person
//! asking, so a menu never offers a screen that would refuse them and a palette
//! never offers a form they could not submit.
//!
//! The menu is built from module manifests. A new module appears in it by
//! existing, with no edit to any client: that is the promise a module contract
//! makes, and this is where it is kept. Which modules, and which screens the
//! platform itself puts in the menu, the product says (`crate::Product`).

use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{entitlement, i18n, permission};

use crate::product;

mod ask;

/// Where a group comes in the menu: its place in the product's list, or after
/// every named one, so a new module still appears with no edit anywhere.
pub fn group_rank(group: &str) -> usize {
    let groups = product().groups();
    groups
        .iter()
        .position(|(known, _)| *known == group)
        .unwrap_or(groups.len())
}

/// A group's colour, from the catalog's list; slate for one nobody named.
pub fn group_accent(group: &str) -> &'static str {
    product()
        .groups()
        .iter()
        .find(|(known, _)| *known == group)
        .map_or("slate", |(_, accent)| accent)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "shell.metrics",
            // Everybody's: the numbers are about this person's own work.
            permission: "shell.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The numbers the dashboard shows: what is waiting for this person",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { metrics(&ctx).await }),
        },
        ActionDef {
            name: "shell.overview",
            // The management overview (spec 038): the owner's and the
            // managers'. Its figures are the modules' own, each in its fill;
            // this answers the period they are for.
            permission: "shell.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The period the management overview is read for; each module adds its own figures",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let period = xlarge_platform::clock::Period::handed(
                        &input,
                        "this_month",
                        ctx.today().date,
                    )?;
                    Ok(serde_json::json!({ "period": period }))
                })
            },
        },
        ActionDef {
            name: "shell.describe",
            // Everybody who is signed in needs this — a customer following
            // their link too — and it says nothing a person could not see by
            // opening the screens it lists, which are filtered for them.
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace, the person, the menu and what they may ask for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // The web client asks for the read actions so it knows what
                    // it may repeat (spec 141). An agent's call says nothing and
                    // gets the shell exactly as before: names of actions are
                    // not workspace data, but they do not belong in a model
                    // answer either.
                    let reads = input
                        .get("reads")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    describe(&ctx, reads).await
                })
            },
        },
        ActionDef {
            name: "shell.set_mode",
            // This person's own tap (spec 153). It writes their choice and
            // says it is a preference, so the chain does not fill with it.
            permission: permission::SHELL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "This person's choice of the menu they see first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: MenuAsked = xlarge_platform::wire::read(input)?;
                    set_mode(&ctx, asked.mode).await
                })
            },
        },
        ActionDef {
            name: "shell.set_company",
            // This person's own company for the session (spec 189). A
            // preference, so the chain does not fill with every switch.
            permission: permission::SHELL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Work in another company this person belongs to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: CompanyAsked = xlarge_platform::wire::read(input)?;
                    set_company(&ctx, &asked.company).await
                })
            },
        },
        ActionDef {
            name: "shell.set_stars",
            // This person's stars (spec 153). A preference, so the chain does
            // not fill with pins. The list replaces the one they had.
            permission: permission::SHELL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The screens this person keeps at the top of the menu",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: StarsAsked = xlarge_platform::wire::read(input)?;
                    set_stars(&ctx, asked.screens).await
                })
            },
        },
        ActionDef {
            name: "shell.seen_tour",
            // This person was shown the tour (spec 153). A preference, so the
            // chain does not fill with it. Saying it again leaves the same row.
            permission: permission::SHELL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "This person has been shown the short tour",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { seen_tour(&ctx).await }),
        },
        ActionDef {
            name: "shell.opened",
            // This person's own count (spec 153). One number per screen, said
            // as a preference so the chain does not fill with openings.
            permission: permission::SHELL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One more opening of a screen, for this person only",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OpenAsked = xlarge_platform::wire::read(input)?;
                    opened(&ctx, &asked.screen).await
                })
            },
        },
        ActionDef {
            name: "shell.ask",
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Find a screen from a sentence typed by a signed-in person",
            personal: &["text"],
            handler: |ctx, input| Box::pin(async move { ask::answer(&ctx, input).await }),
        },
        ActionDef {
            name: "shell.search",
            // Everybody signed in: what it finds is filtered by the lists
            // themselves, each asked as the person asking.
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Records of every list this person may open that match what they typed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Searched = xlarge_platform::wire::read(input)?;
                    search(&ctx, &asked.query, asked.cursor.as_deref()).await
                })
            },
        },
    ]
}

/// The menu this person asked to see first (spec 153).
#[derive(serde::Deserialize)]
struct MenuAsked {
    mode: xlarge_platform::simple::Mode,
}

/// The screen this person just opened (spec 153).
#[derive(serde::Deserialize)]
struct OpenAsked {
    screen: String,
}

/// The stars this person wants kept, in order, newest last (spec 153).
#[derive(serde::Deserialize)]
struct StarsAsked {
    #[serde(default)]
    screens: Vec<String>,
}

/// Keep this person's stars. A name that is not a screen this build has is
/// dropped. A portal, a guest and a script have no account to keep a list on,
/// so the call changes nothing. An account's list is a preference.
async fn set_stars(ctx: &Ctx, screens: Vec<String>) -> Result<serde_json::Value> {
    let user = ctx.principal().user.as_str();
    if !xlarge_platform::simple::is_account(user) {
        return Ok(xlarge_platform::registry::unchanged(
            serde_json::json!({ "stars": [] }),
        ));
    }
    let registry = crate::registry()?;
    let known: Vec<String> = screens
        .into_iter()
        .filter(|screen| {
            xlarge_platform::simple::screen_of(screen)
                .is_some_and(|name| registry.screen(name).is_some())
        })
        .collect();
    let Some(kept) = xlarge_platform::simple::keep(ctx.handle(), user, &known).await? else {
        return Ok(xlarge_platform::registry::unchanged(
            serde_json::json!({ "stars": [] }),
        ));
    };
    Ok(xlarge_platform::registry::preference(
        serde_json::json!({ "stars": kept }),
    ))
}

/// Add one to this person's count for a screen this build actually has.
///
/// A portal, a guest and a script have no account to keep a count on. A name
/// that is not a screen is not stored. Either way the call changes nothing
/// the chain would record.
async fn opened(ctx: &Ctx, screen: &str) -> Result<serde_json::Value> {
    let bare = xlarge_platform::simple::screen_of(screen);
    let user = ctx.principal().user.as_str();
    let known = bare.is_some_and(|name| {
        crate::registry()
            .ok()
            .is_some_and(|registry| registry.screen(name).is_some())
    });
    let Some(bare) = bare.filter(|_| known && xlarge_platform::simple::is_account(user)) else {
        return Ok(xlarge_platform::registry::unchanged(
            serde_json::json!({ "screen": bare.unwrap_or(screen) }),
        ));
    };
    let Some(count) = xlarge_platform::simple::note(ctx.handle(), user, bare).await? else {
        return Ok(xlarge_platform::registry::unchanged(
            serde_json::json!({ "screen": bare }),
        ));
    };
    Ok(xlarge_platform::registry::preference(serde_json::json!({
        "screen": bare,
        "count": count,
    })))
}

/// Remember that this person was shown the tour. A portal, a guest and a
/// script have no account to keep that on, so the call changes nothing.
async fn seen_tour(ctx: &Ctx) -> Result<serde_json::Value> {
    let user = ctx.principal().user.as_str();
    if !xlarge_platform::simple::note_tour(ctx.handle(), user).await? {
        return Ok(xlarge_platform::registry::unchanged(
            serde_json::json!({ "seen": false }),
        ));
    }
    Ok(xlarge_platform::registry::preference(
        serde_json::json!({ "seen": true }),
    ))
}

#[derive(serde::Deserialize)]
struct CompanyAsked {
    company: String,
}

/// Work in another company on this session. Only a company the person
/// belongs to is accepted. A portal, a guest and a script have no membership
/// to switch, and are told to sign in.
async fn set_company(ctx: &Ctx, company: &str) -> Result<serde_json::Value> {
    let Some(session) = ctx
        .principal()
        .session
        .clone()
        .filter(|text| !text.is_empty())
    else {
        return Err(xlarge_platform::error::AppError::unauthorized(
            "identity.no_session",
        ));
    };
    let company = company.trim();
    xlarge_platform::identity::set_current_company(
        ctx.handle(),
        &session,
        &ctx.principal().user,
        company,
    )
    .await?;
    Ok(xlarge_platform::registry::preference(
        serde_json::json!({ "currentCompany": company }),
    ))
}

/// Keep this person's tap. A portal, a guest and a script have no account to
/// keep one on, so the call changes nothing and says so. A real account's tap
/// is a preference: the row is theirs, and the chain does not record it.
async fn set_mode(ctx: &Ctx, mode: xlarge_platform::simple::Mode) -> Result<serde_json::Value> {
    let user = ctx.principal().user.as_str();
    if !xlarge_platform::simple::is_account(user) {
        let seeing = xlarge_platform::simple::effective(ctx.handle(), user).await?;
        return Ok(xlarge_platform::registry::unchanged(
            serde_json::json!({ "mode": seeing.as_str() }),
        ));
    }
    xlarge_platform::simple::choose(ctx.handle(), user, mode).await?;
    Ok(xlarge_platform::registry::preference(
        serde_json::json!({ "mode": mode.as_str() }),
    ))
}

/// What somebody typed into the palette.
#[derive(serde::Deserialize)]
struct Searched {
    cursor: Option<String>,
    #[serde(default)]
    query: String,
}

/// How many rows the palette shows from each list: enough to recognise the
/// one wanted, few enough that twenty lists fit on one screen.
const FOUND_PER_LIST: usize = xlarge_platform::page::PALETTE_LIMIT as usize;

/// A list the palette asks: a menu screen whose table searches its own rows.
struct Searchable {
    /// The screen, as the menu names it.
    screen: String,
    /// The menu's word for it, and its icon.
    label: String,
    icon: String,
    /// The action behind its rows, and the constants the screen asks it with.
    action: String,
    input: serde_json::Map<String, serde_json::Value>,
    /// Where a row of it leads: the table's own `row_action`, when it has one.
    opens: Option<String>,
    /// The row's fields a person recognises it by: the first column, and the
    /// one that grows, as they cross the wire.
    title: String,
    detail: Option<String>,
}

/// The palette's record search (spec 008): every list in this person's menu
/// that has a search box is asked with what they typed, as them, a few rows
/// each. What a list would not show them it does not show here either, and a
/// list they may not open is never asked.
async fn search(ctx: &Ctx, query: &str, cursor: Option<&str>) -> Result<serde_json::Value> {
    let query = query.trim();
    // One letter finds everything. A customer following a link is asked
    // nothing special: the only list in their menu is their own samples.
    if query.chars().count() < 2 {
        return Ok(serde_json::json!({ "rows": [] }));
    }
    let registry = crate::registry()?;
    let mut menu: Vec<(String, String, String)> = product()
        .platform_nav()
        .iter()
        .map(|(surface, label, _, _, icon)| {
            (surface.to_string(), label.to_string(), icon.to_string())
        })
        .collect();
    for manifest in product().manifests()? {
        if !ctx.entitled().contains(&manifest.key) && !entitlement::is_platform(&manifest.key) {
            continue;
        }
        for entry in &manifest.extends.nav {
            menu.push((
                entry.surface.clone(),
                entry.label.clone(),
                entry.icon.clone().unwrap_or_else(|| "circle".into()),
            ));
        }
    }
    // Continue only lists that had no hits yet. Always rebuild the menu and
    // check its permissions, never take an action name from a cursor.
    let resume: Option<std::collections::BTreeMap<String, String>> = cursor
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| xlarge_platform::error::AppError::new("page.bad_cursor"))?;
    let lists: Vec<Searchable> = menu
        .into_iter()
        .filter(|(surface, _, _)| {
            resume
                .as_ref()
                .is_none_or(|pages| pages.contains_key(surface))
        })
        .filter(|(surface, _, _)| may_open(ctx, &registry, surface))
        .filter_map(|(surface, label, icon)| searchable(surface, label, icon))
        .filter(|list| registry.authorize(ctx, &list.action).is_ok())
        .collect();

    let answers = futures::future::join_all(lists.iter().map(|list| {
        let mut input = list.input.clone();
        if let Some(pages) = &resume {
            input.insert("cursor".into(), serde_json::json!(pages[&list.screen]));
        }
        input.insert("query".into(), serde_json::json!(query));
        input.insert("limit".into(), serde_json::json!(FOUND_PER_LIST));
        registry.call(ctx, &list.action, serde_json::Value::Object(input))
    }))
    .await;

    let mut more = std::collections::BTreeMap::new();
    let mut found = vec![];
    for (list, answer) in lists.iter().zip(answers) {
        // One list refusing, or failing, is one list with nothing to offer;
        // the others still answer.
        let Ok(answer) = answer else { continue };
        let rows = answer
            .get("rows")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        if rows.is_empty()
            && let Some(next) = answer["nextCursor"].as_str()
        {
            more.insert(&list.screen, next.to_owned());
        }
        for row in rows.iter().take(FOUND_PER_LIST) {
            let Some(id) = row.get("id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(title) = said(row.get(&list.title)) else {
                continue;
            };
            let detail = list
                .detail
                .as_ref()
                .and_then(|field| said(row.get(field)))
                .filter(|detail| *detail != title);
            // A row opens its own screen where the list has one, and the list
            // itself, narrowed to what was typed, where it has not.
            let (screen, about) = match &list.opens {
                Some(screen) => (screen.clone(), serde_json::json!({ "id": id })),
                None => (
                    format!("{}{}", xlarge_catalog::SCREEN, list.screen),
                    serde_json::json!({ "query": query }),
                ),
            };
            found.push(serde_json::json!({
                "screen": screen,
                "about": about,
                "title": title,
                "detail": detail,
                "list": list.label,
                "icon": list.icon,
            }));
        }
    }
    let mut result = serde_json::json!({ "rows": found });
    if !more.is_empty() {
        result["nextCursor"] = serde_json::json!(more).to_string().into();
    }
    Ok(result)
}

/// A value as a person reads it in a list: text as it is, a number written
/// out; nothing for an empty value or a structure.
fn said(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// A menu screen the palette may ask, when its own list has a search box.
fn searchable(surface: String, label: String, icon: String) -> Option<Searchable> {
    let text = product().surface(&surface).ok()?;
    let def = xlarge_catalog::SurfaceDef::parse(text).ok()?;
    let query = def.query.as_ref()?;
    let table = def.components.iter().find(|component| {
        component.component_type == xlarge_catalog::component::TABLE
            && matches!(
                component.properties.get("search"),
                Some(toml::Value::Boolean(true))
            )
            && component
                .properties
                .get("rows")
                .and_then(toml::Value::as_str)
                .and_then(|rows| rows.trim_start_matches('/').split('/').next())
                == Some(query.key())
    })?;
    let columns = table.properties.get("columns")?.as_array()?;
    let field = |column: &toml::Value| {
        column
            .get("field")
            .and_then(toml::Value::as_str)
            .map(xlarge_catalog::surface::camel_case)
    };
    let title = field(columns.first()?)?;
    let detail = columns
        .iter()
        .find(|column| matches!(column.get("grow"), Some(toml::Value::Boolean(true))))
        .and_then(field);
    let input = query
        .with
        .iter()
        .flatten()
        .map(|(name, value)| {
            (
                name.clone(),
                serde_json::to_value(value).unwrap_or_default(),
            )
        })
        .collect();
    Some(Searchable {
        screen: surface,
        label,
        icon,
        action: query.action.clone(),
        input,
        opens: table
            .properties
            .get("row_action")
            .and_then(toml::Value::as_str)
            .map(str::to_string),
        title,
        detail,
    })
}

/// The dashboard's numbers, from one action, so the screen draws what the
/// server counted rather than counting anything itself.
///
/// - `waitingForMe`: the approvals this person could decide right now, the
///   same list their inbox shows.
/// - `myPending`: the requests this person asked for that nobody has decided.
/// - `myActivities`: the activities still open for this person.
/// - `nothingWaiting`: the personal counts are all zero. The dashboard
///   also checks the module cards once their reads have answered.
async fn metrics(ctx: &Ctx) -> Result<serde_json::Value> {
    let user = ctx.principal().user.clone();
    // Counted in the database rather than read and measured here: this is one
    // integer on a dashboard, and reading every waiting step to find its length
    // was 1.7 s at three thousand of them (measured 2026-09-21).
    let waiting = xlarge_platform::approval::waiting_for(ctx.handle(), &user).await?;
    let mine = xlarge_platform::approval::pending_asked_by(ctx.handle(), &user).await?;
    let open = xlarge_platform::activities::open_count(ctx).await?;
    Ok(serde_json::json!({
        "waitingForMe": waiting,
        "myPending": mine,
        "myActivities": open,
        "nothingWaiting": waiting == 0 && mine == 0 && open == 0,
    }))
}

/// Only the assembled screen knows which cards this person can see.
/// Read their counts from the same paths as the tiles, without repeating
/// a module read or treating a money balance as a count.
pub(crate) fn finish_dashboard(def: &xlarge_catalog::SurfaceDef, model: &mut serde_json::Value) {
    if def.surface != TODAY || model["metrics"]["nothingWaiting"] != true {
        return;
    }
    let waiting = def.components.iter().any(|component| {
        let props = &component.properties;
        component.component_type == xlarge_catalog::component::METRIC
            && props.get("format").and_then(|v| v.as_str()) == Some("number")
            && props
                .get("value")
                .and_then(|v| v.as_str())
                .and_then(|path| model.pointer(path))
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|count| count > 0)
    });
    model["metrics"]["nothingWaiting"] = serde_json::json!(!waiting);
}

/// The shell's own first screen, on every workspace's menu.
const TODAY: &str = "shell.dashboard";

/// A screen a module declared its kind's home (`[[extends.nav]] home = true`,
/// spec 207 §4 (4)), kept only when this person may open it.
struct Home {
    screen: String,
    tour: Option<String>,
    order: i32,
}

/// Whether this menu holds `screen`, so this person may open it.
fn opens(nav: &[serde_json::Value], screen: &str) -> bool {
    nav.iter().any(|entry| {
        entry["screen"].as_str().is_some_and(|named| {
            named == screen || named.strip_prefix(xlarge_catalog::SCREEN) == Some(screen)
        })
    })
}

/// The short list for the kind this menu belongs to (spec 153).
///
/// Today and the home screens the modules declared, when this person may
/// open at least one of them. A menu with no home screen has no curated rows.
/// Today is on every workspace, so it is not enough on its own to make a list.
fn suggested_for(nav: &[serde_json::Value], homes: &[Home]) -> Vec<String> {
    if homes.is_empty() {
        return Vec::new();
    }
    let mut list = Vec::new();
    if opens(nav, TODAY) {
        list.push(TODAY.to_string());
    }
    list.extend(homes.iter().map(|home| home.screen.clone()));
    list
}

/// The short tour for the kind this menu belongs to (spec 153).
///
/// A menu with home screens gets today, each home screen's own step, the
/// switch, search, the bubble. Any other menu gets the general four: the
/// switch, search, show-all, the bubble. A step that points at a screen is
/// left out when this person may not open it. Never more than five.
fn tour_for(nav: &[serde_json::Value], homes: &[Home]) -> Vec<serde_json::Value> {
    let mut steps = Vec::new();
    let mut push = |id: &str, screen: Option<&str>| {
        if steps.len() >= xlarge_platform::simple::TOUR_MOST {
            return;
        }
        let mut step = serde_json::json!({ "step": id });
        if let Some(screen) = screen {
            step["screen"] = serde_json::json!(screen);
        }
        steps.push(step);
    };
    if !homes.is_empty() {
        if opens(nav, TODAY) {
            push("shell.tour.today", Some(TODAY));
        }
        for home in homes {
            if let Some(step) = &home.tour {
                push(step, Some(&home.screen));
            }
        }
        push("shell.tour.switch", None);
        push("shell.tour.search", None);
        push("shell.tour.bubble", None);
    } else {
        push("shell.tour.switch", None);
        push("shell.tour.search", None);
        push("shell.tour.show_all", None);
        push("shell.tour.bubble", None);
    }
    steps
}

async fn describe(ctx: &Ctx, with_reads: bool) -> Result<serde_json::Value> {
    let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
    let registry = crate::registry()?;

    // The menu: every navigation entry of every module this workspace may use,
    // minus the ones this person would be refused at. The platform's own
    // screens are in it too, because who is here is part of the product rather
    // than a setting hidden behind a cog.
    let mut nav = vec![];
    // The home screens the modules declared, of those this person may open:
    // the kind's short list and tour, which the shell does not name itself.
    let mut homes: Vec<Home> = vec![];
    // The menu's count is this person's open activities. Zero draws nothing,
    // so a menu that had no count stays the same shape.
    let open_activities = xlarge_platform::activities::open_count(ctx).await?;
    // A customer's portal session is shown the portal and nothing else, and
    // the portal is shown to nobody else (`may_open`, `permission::allows_for`).
    for &(surface, label, group, order, icon) in product().platform_nav() {
        if may_open(ctx, &registry, surface) {
            let mut entry = serde_json::json!({
                "screen": format!("{}{}", xlarge_catalog::SCREEN, surface),
                "label": label,
                "group": group,
                "order": order,
                "icon": icon,
                "accent": group_accent(group),
            });
            if surface == "activities.mine" && open_activities > 0 {
                entry["badge"] = serde_json::json!(open_activities);
            }
            nav.push(entry);
        }
    }
    for manifest in product().manifests()? {
        if !ctx.entitled().contains(&manifest.key) && !entitlement::is_platform(&manifest.key) {
            continue;
        }
        // The first screen of a module is the first one its manifest names:
        // the module's own order, not the menu's, which a person may arrange.
        let first = manifest
            .extends
            .nav
            .first()
            .map(|entry| entry.surface.as_str());
        for entry in &manifest.extends.nav {
            if !may_open(ctx, &registry, &entry.surface) {
                continue;
            }
            if entry.home {
                homes.push(Home {
                    screen: entry.surface.clone(),
                    tour: entry.tour.clone(),
                    order: entry.order,
                });
            }
            let mut shown = serde_json::json!({
                "screen": format!("{}{}", xlarge_catalog::SCREEN, entry.surface),
                "label": entry.label,
                "group": entry.group,
                "order": entry.order,
                // Every entry names one: the module tests refuse an entry
                // without an icon the client draws. The dot is for a build
                // that somehow has one anyway.
                "icon": entry.icon.as_deref().unwrap_or("circle"),
                "accent": group_accent(&entry.group),
            });
            if let Some(stage) = manifest.stage {
                shown["stage"] = serde_json::json!(stage.as_str());
                if Some(entry.surface.as_str()) == first {
                    shown["first"] = serde_json::json!(true);
                }
            }
            nav.push(shown);
        }
    }
    homes.sort_by(|a, b| (a.order, &a.screen).cmp(&(b.order, &b.screen)));
    // In the order the workspace's owner arranged, where one did (spec 081):
    // what the order does not name comes after what it names, in the
    // product's own order, so a module switched on later is at the end of its
    // group. A person's favourites come first in the client, as before.
    let arranged = xlarge_platform::menu::get(ctx.handle()).await?;
    nav.sort_by_key(|entry| {
        let group = entry["group"].as_str().unwrap_or_default().to_string();
        let screen = entry["screen"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches(xlarge_catalog::SCREEN)
            .to_string();
        let order = entry["order"].as_i64().unwrap_or_default();
        (
            arranged.group_at(&group, group_rank(&group)),
            group,
            arranged.screen_at(&screen, order),
        )
    });

    // The palette: the screens in the menu, which the client already has, and
    // every form this person could complete, found by what it does. A form is
    // offered when its submit action is one they may call.
    //
    // Never a bare action. The palette used to offer every action this person
    // could call, and a click sent it with nothing filled in: a write that
    // needs a name answered "this field is missing" with no field to fill, and
    // one that needs nothing ran with no confirmation and nothing to show. An
    // action is completed on the screen made for it, and its name is the
    // screen's title in the person's language rather than a summary in English.
    let mut palette = vec![];
    for (surface, text) in product().surfaces() {
        let module = entitlement::module_of(surface);
        if !ctx.entitled().contains(module) && !entitlement::is_platform(module) {
            continue;
        }
        let Ok(def) = xlarge_catalog::SurfaceDef::parse(text) else {
            continue;
        };
        // A screen about one record is opened from that record, never from
        // the palette, which has no record to give it: opened bare it could
        // only refuse itself (the phase-3 audit, spec 010).
        if needs_a_record(&def) {
            continue;
        }
        let submits = def
            .components
            .iter()
            .filter_map(|component| component.properties.get("submit"))
            .filter_map(|submit| submit.as_str());
        for action in submits {
            // One entry for a screen, however many forms it holds.
            let screen = format!("{}{}", xlarge_catalog::SCREEN, surface);
            if palette
                .iter()
                .any(|entry: &serde_json::Value| entry["screen"] == screen)
            {
                continue;
            }
            if registry.authorize(ctx, action).is_ok() {
                palette.push(serde_json::json!({
                    "screen": format!("{}{}", xlarge_catalog::SCREEN, surface),
                    "label": def.title,
                    "does": action,
                }));
            }
        }
    }

    // Which actions only read (spec 141): the client repeats one of these,
    // and never a write, when a busy server sends it away with `Retry-After`.
    // The API document already names every action and its kind, so this only
    // saves the client a second request to learn the same thing.
    let mut reads: Vec<&str> = registry
        .iter()
        .filter(|def| def.kind == ActionKind::Read)
        .map(|def| def.name)
        .collect();
    reads.sort_unstable();

    // The logo its reports carry, at the top of its menu (spec 007).
    let branding = xlarge_platform::branding::get(ctx.handle()).await?;
    // Which menu this person sees first (spec 153): their tap, or the default.
    let menu_mode = xlarge_platform::simple::effective(ctx.handle(), &ctx.principal().user).await?;
    // How often this person opened each screen. Only theirs (spec 153).
    let opened = xlarge_platform::simple::opened_by(ctx.handle(), &ctx.principal().user).await?;
    // The stars they pinned. No row yet is not the same as an empty list: the
    // client copies this browser's stars once, and only when there is no row.
    let stars = xlarge_platform::simple::stars_of(ctx.handle(), &ctx.principal().user).await?;
    let stars_kept = stars.is_some();
    let stars = stars.unwrap_or_default();
    let tour_due = xlarge_platform::simple::tour_due(ctx.handle(), &ctx.principal().user).await?;
    // The companies this person may switch to (spec 189). One company, or a
    // session that sees every company, sends none: the header hides the
    // control, and the answer stays the shape it had. The id `the` is three
    // letters, which a leak check would treat as the English word.
    let mine = ctx.companies();
    let switching = !ctx.sees_every_company() && mine.len() >= 2;
    let mut companies = Vec::new();
    if switching {
        for id in &mine {
            let company = xlarge_platform::identity::company_of(ctx.handle(), id).await?;
            companies.push(serde_json::json!({ "id": company.id, "name": company.name }));
        }
    }

    // How many places each currency's amounts are written to, from the module
    // that owns the list, so the browser keeps none of its own. A code that is
    // not in it has two. A build without that module says nothing.
    let places: Option<std::collections::BTreeMap<String, u32>> =
        xlarge_platform::lookup::ask(ctx.handle(), "currency.places", serde_json::Value::Null)
            .await?;

    // The portal principal's staff role is an internal limit. A portal
    // visitor has no staff account or email address in this workspace.
    let role = match ctx.principal().portal.as_deref() {
        Some(subject) if subject.starts_with("subcontractor:") => "subcontractor",
        Some(_) => "customer",
        None => ctx.role().as_str(),
    };
    let (name, email) = if ctx.principal().is_person() && ctx.principal().portal.is_none() {
        let account =
            xlarge_platform::identity::get_by_id(ctx.handle(), &ctx.principal().user).await?;
        (Some(account.name), account.email)
    } else {
        (None, String::new())
    };
    let mut described = serde_json::json!({
        "person": {
            "name": name,
            "email": email,
            "role": role,
            // Looking without changing (spec 131): the shell says so above
            // every screen, with the way back.
            "viewOnly": ctx.principal().view_only,
        },
        "workspace": {
            "key": tenant.key,
            "name": tenant.name,
            "timezone": tenant.timezone,
            "baseCurrency": tenant.base_currency,
            "logo": branding.logo,
        },
        "languages": i18n::LANGUAGES,
        "menuMode": menu_mode.as_str(),
        "opened": opened,
        "stars": stars,
        "starsKept": stars_kept,
        // The kind's short list, already limited to screens this person may
        // open. A kind with no list sends none (spec 153).
        "suggested": suggested_for(&nav, &homes),
        // The kind's tour, at most five steps, and whether to show it now.
        // A person who was shown it, and one who already worked here, get
        // the steps still, so Help can open them, and tourDue false.
        "tour": tour_for(&nav, &homes),
        "tourDue": tour_due,
        "nav": nav,
        "palette": palette,
        // YerlyBot's bubble, when this server has it on (spec 036).
        "helper": crate::helper::described(ctx),
    });
    if switching {
        described["companies"] = serde_json::Value::Array(companies);
        described["currentCompany"] = serde_json::json!(ctx.current_company());
    }
    if let Some(places) = places {
        described["currencyPlaces"] = serde_json::json!(places);
    }
    if with_reads {
        described["reads"] = serde_json::json!(reads);
    }
    Ok(described)
}

/// The permission a screen needs: the one its query action needs, because
/// opening a screen that reads rows is reading those rows.
/// Whether a screen is about one record, and so can be opened only with one:
/// its own query reads a record, or one of its reads does.
pub fn needs_a_record(def: &xlarge_catalog::SurfaceDef) -> bool {
    def.about.is_some() || def.reads.iter().any(|read| read.about.is_some())
}

/// Whether this person may open a screen of the menu: the permission of the
/// action it reads, or, for a screen that reads nothing, anybody signed in but
/// a customer following a link. One rule for the menu and for the palette's
/// record search, so the palette never finds a row on a list the menu would
/// not have offered.
pub fn may_open(ctx: &Ctx, registry: &xlarge_platform::registry::Registry, surface: &str) -> bool {
    // The owner looking without changing (spec 131) opens no screen that is
    // only a form to change something: its form would be refused.
    if ctx.principal().view_only && only_writes(registry, surface) {
        return false;
    }
    let by_role = match surface_permission(registry, surface) {
        Some(permission) => permission::allows_for(ctx.principal(), permission),
        None => ctx.principal().portal.is_none(),
    };
    // A portal session sees the portal of the kind its subject names. A
    // subcontractor's subject is `subcontractor:<partner>`; a customer's has
    // no namespace, and sees every portal but one reserved for a supplier.
    // Without this a customer's menu offered a subcontractor's orders, which
    // the actions below then refused (spec 178, C27).
    let by_portal = portal_sees(ctx, surface);
    // A mounted set the product gated (spec 166): its screens follow the same
    // answer the registry gives its actions, after the role's own.
    let by_product = crate::product()
        .mount()
        .is_none_or(|mount| !mount.covers_surface(surface) || mount.permits(ctx));
    by_role && by_portal && by_product
}

/// Whether this portal session may see this screen's module: a namespaced
/// subject is a supplier's and sees only the module it names; an un-namespaced
/// one is a customer's and sees every portal except that one.
fn portal_sees(ctx: &Ctx, surface: &str) -> bool {
    let Some(subject) = ctx.principal().portal.as_deref() else {
        return true;
    };
    let module = entitlement::module_of(surface);
    if subject.starts_with("subcontractor:") {
        module == "subcontracting"
    } else {
        module != "subcontracting"
    }
}

/// Whether a screen reads nothing and its forms only write.
fn only_writes(registry: &xlarge_platform::registry::Registry, surface: &str) -> bool {
    let Ok(text) = product().surface(surface) else {
        return false;
    };
    let Ok(def) = xlarge_catalog::SurfaceDef::parse(text) else {
        return false;
    };
    if def.query.is_some() || !def.reads.is_empty() {
        return false;
    }
    let mut submits = def
        .components
        .iter()
        .filter_map(|component| component.properties.get("submit"))
        .filter_map(|submit| submit.as_str())
        .peekable();
    submits.peek().is_some()
        && submits.all(|submit| {
            registry
                .get(submit)
                .is_ok_and(|def| def.kind == xlarge_platform::registry::ActionKind::Write)
        })
}

fn surface_permission(
    registry: &xlarge_platform::registry::Registry,
    surface: &str,
) -> Option<&'static str> {
    let text = product().surface(surface).ok()?;
    let def = xlarge_catalog::SurfaceDef::parse(text).ok()?;
    let query = def.query.as_ref()?;
    registry.get(&query.action).ok().map(|def| def.permission)
}

#[cfg(test)]
mod tests {
    //! The shell names no kind's screens: these are made-up home screens, as
    //! a module would declare them (spec 207 §4 (4)).
    use super::{Home, suggested_for, tour_for};

    fn entry(screen: &str) -> serde_json::Value {
        serde_json::json!({ "screen": format!("screen:{screen}") })
    }

    fn home(screen: &str, tour: Option<&str>) -> Home {
        Home {
            screen: screen.to_string(),
            tour: tour.map(str::to_string),
            order: 0,
        }
    }

    fn steps(nav: &[serde_json::Value], homes: &[Home]) -> Vec<String> {
        tour_for(nav, homes)
            .into_iter()
            .map(|step| step["step"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn the_short_list_is_today_and_the_home_screens_this_person_may_open() {
        let nav = vec![
            entry("shell.dashboard"),
            entry("kiln.batches"),
            entry("kiln.firings"),
        ];
        let homes = [home("kiln.batches", None), home("kiln.firings", None)];
        assert_eq!(
            suggested_for(&nav, &homes),
            vec!["shell.dashboard", "kiln.batches", "kiln.firings"]
        );
        // Today is not one this person may open, so it is not offered.
        assert_eq!(
            suggested_for(&[entry("kiln.batches")], &homes[..1]),
            vec!["kiln.batches"]
        );
        // Today is on every menu. It is not enough to invent a list.
        assert!(suggested_for(&[entry("shell.dashboard"), entry("partners.list")], &[]).is_empty());
    }

    #[test]
    fn a_kind_with_home_screens_has_its_own_five() {
        let nav = vec![
            entry("shell.dashboard"),
            entry("kiln.batches"),
            entry("kiln.firings"),
            entry("partners.list"),
        ];
        let homes = [
            home("kiln.batches", Some("kiln.tour.batch")),
            home("kiln.firings", None),
        ];
        let tour = tour_for(&nav, &homes);
        assert_eq!(tour.len(), 5);
        assert!(tour.len() <= xlarge_platform::simple::TOUR_MOST);
        assert_eq!(
            steps(&nav, &homes),
            vec![
                "shell.tour.today",
                "kiln.tour.batch",
                "shell.tour.switch",
                "shell.tour.search",
                "shell.tour.bubble",
            ]
        );
        assert_eq!(tour[0]["screen"], "shell.dashboard");
        assert_eq!(tour[1]["screen"], "kiln.batches");
        assert!(tour[2].get("screen").is_none());
    }

    #[test]
    fn a_tour_is_never_more_than_five() {
        let nav = vec![entry("shell.dashboard")];
        let homes = [
            home("kiln.a", Some("kiln.tour.a")),
            home("kiln.b", Some("kiln.tour.b")),
            home("kiln.c", Some("kiln.tour.c")),
        ];
        assert_eq!(
            tour_for(&nav, &homes).len(),
            xlarge_platform::simple::TOUR_MOST
        );
    }

    #[test]
    fn a_kind_with_no_home_screen_gets_the_general_four() {
        let nav = vec![entry("shell.dashboard"), entry("partners.list")];
        assert_eq!(
            steps(&nav, &[]),
            vec![
                "shell.tour.switch",
                "shell.tour.search",
                "shell.tour.show_all",
                "shell.tour.bubble",
            ]
        );
    }

    #[test]
    fn a_screen_this_person_may_not_open_is_not_a_step() {
        let nav = vec![entry("kiln.firings")];
        assert_eq!(
            steps(&nav, &[home("kiln.firings", None)]),
            vec![
                "shell.tour.switch",
                "shell.tour.search",
                "shell.tour.bubble",
            ]
        );
    }
}
