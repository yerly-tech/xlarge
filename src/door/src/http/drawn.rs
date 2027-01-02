// file-size: `drawn` is one function of about 860 lines, a screen drawn for one person; cutting it would change code, not move it.
//! A screen drawn for the person who asked for it.

use xlarge_platform::agents::Level;

use super::*;

/// What the door itself puts in a screen's data model, beside what the screen
/// reads: no answer of any action.
const THE_DOOR_S: [&str; 5] = [
    NOTE,
    TRIAL,
    xlarge_catalog::PERIOD,
    xlarge_catalog::FOLLOW,
    xlarge_catalog::MORE,
];

/// Where a trial's days left are held (spec 145).
const TRIAL: &str = "_trial";

/// One read of a screen. For an outside agent, the answer as the tool of the
/// same name shows it (spec 211 §6): a screen is no way round the mask.
async fn answered(
    api: &Api,
    ctx: &Ctx,
    action: &str,
    input: serde_json::Value,
    agent: Option<Level>,
) -> Result<serde_json::Value, AppError> {
    let answer = api.registry.call(ctx, action, input).await?;
    Ok(match agent {
        None => answer,
        Some(level) => xlarge_platform::connector::shown_to_the_agent(
            &api.registry,
            api.registry.get(action)?,
            level,
            answer,
        ),
    })
}

/// Refuse an outside agent a screen holding anything that did not come
/// through the mask: what no action answered has no fields to mask by.
fn all_masked(
    data: &serde_json::Map<String, serde_json::Value>,
    masked: &std::collections::HashSet<String>,
) -> Result<(), AppError> {
    match data
        .keys()
        .find(|key| !masked.contains(*key) && !THE_DOOR_S.contains(&key.as_str()))
    {
        None => Ok(()),
        Some(key) => {
            tracing::error!(key, "refused: a screen's data no mask covers, to an agent");
            Err(AppError::forbidden("screen.refused"))
        }
    }
}

pub(crate) async fn drawn(
    api: &Api,
    name: &str,
    ctx: Option<&Ctx>,
    about: &serde_json::Value,
    given: serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<Envelope<ServerMessage>>, ApiError> {
    drawn_for(api, name, ctx, about, given, None).await
}

/// `drawn`, for a person or, where `agent` says how much it is shown, for an
/// outside agent acting for them.
pub(crate) async fn drawn_for(
    api: &Api,
    name: &str,
    ctx: Option<&Ctx>,
    about: &serde_json::Value,
    given: serde_json::Map<String, serde_json::Value>,
    agent: Option<Level>,
) -> Result<Vec<Envelope<ServerMessage>>, ApiError> {
    // A stranger asking for anything but the doors is told to sign in
    // before the name is looked up. The client asks for its home screen at
    // boot, and a product that did not serve that name sent its strangers "no
    // such screen" instead of the door (Yerly, 2026-09-30); and which screens
    // a product has is nobody's business before they sign in.
    if ctx.is_none() && !before_a_session(name) {
        return Err(AppError::unauthorized("identity.no_session").into());
    }
    let text = match crate::second_step::text_of(name) {
        Some(text) => text,
        None => product().surface(name)?,
    };
    let def = SurfaceDef::parse(text).map_err(|err| {
        tracing::error!(surface = %name, error = %err, "surface definition is invalid");
        AppError::internal("surface.invalid")
    })?;
    // A front screen that read anything would need the session it is shown
    // for want of, and a stranger sent to it would be sent to it again.
    if crate::front_screen() == Some(name) && (def.query.is_some() || !def.reads.is_empty()) {
        tracing::error!(surface = %name, "a front screen reads, and is drawn with no session");
        return Err(AppError::internal("surface.front_screen_reads").into());
    }
    // What other modules hang in its slots, before anything is checked or
    // drawn: a fill is held to the screen's own rules (ADR 0025).
    let mut def = product().filled(def, ctx)?;
    // A list with a stage or a state is a board (spec 178). Before the check,
    // and before a drag is taken off for someone who may not make the change.
    def.infer_boards();
    def.validate().map_err(|err| {
        tracing::error!(surface = %name, %err, "surface definition failed validation");
        AppError::internal("surface.invalid")
    })?;
    // A screen about the one record it always shows is opened on it when it
    // is opened about none, from the menu (spec 126).
    let defaulted;
    let about = match (&def.subject, about.get("id")) {
        (Some(subject), None) => {
            let mut opened = about.as_object().cloned().unwrap_or_default();
            opened.insert("id".into(), serde_json::json!(subject));
            defaulted = serde_json::Value::Object(opened);
            &defaulted
        }
        _ => about,
    };
    // An action that asks to be confirmed is confirmed on a screen too: the
    // button or form that sends it says so, and the renderer asks before it
    // sends. The registry said it, and the web sent a disposal on one press
    // (the phase-3 audit). A `Confirm` is itself the asking.
    for component in &mut def.components {
        if component.component_type == xlarge_catalog::component::CONFIRM {
            continue;
        }
        let sends = component
            .properties
            .get("submit")
            .or_else(|| component.properties.get("action"))
            .and_then(|value| value.as_str());
        if sends.is_some_and(|action| api.registry.get(action).is_ok_and(|def| def.confirm)) {
            component
                .properties
                .insert("confirm".into(), toml::Value::Boolean(true));
        }
    }

    // Opening a screen is an action, and it goes through the same door with the
    // same session, the same entitlement and the same permission as the action
    // behind it (ADR 0012). A screen that reads rows gets all three from the
    // `registry.call` below. A form reads nothing, so it is checked here against
    // what its own button would do: without this, the invite form — owner only,
    // with the closed list of roles in it — was drawn for a caller with no token
    // at all, and the adjust form for a workspace that was never granted stock.
    //
    // Which screens come before a session is a list, not a shape. Thirteen forms
    // happened to carry no query and were public because of it, which is nobody's
    // decision; the doors are.
    //
    // A screen that reads is a different case. Its forms and buttons are what
    // a person may do about what they are reading, and one they may not is
    // left off — a read-only colleague used to be refused a whole sample
    // because it carried a disposal form, while the export of the very same
    // screen was served to them (the phase-3 audit). What they may not do is
    // still refused at the door if they send it anyway.
    // A door screen offers the way to another door screen only where the
    // product answers what that screen sends: a product with no passwords
    // shows no "use a password" (spec 012). Nor a button to a door that is
    // this very screen under its other name: a product whose people only have
    // codes serves the code screen as `auth.sign-in` too, and the button led
    // back to where it was (Yerly, 2026-09-30).
    // A button to a screen this build does not serve is not drawn, on any
    // screen: the platform's account screen offers "Password", and a product
    // whose people have no passwords serves no password screen — the button
    // led to "no such screen" (Yerly, spec 029).
    def.components.retain(|component| {
        component
            .properties
            .get("action")
            .and_then(|value| value.as_str())
            .and_then(|action| action.strip_prefix("screen:"))
            .is_none_or(|screen| product().surface(screen).is_ok())
    });
    if before_a_session(&def.surface) {
        def.components.retain(|component| {
            let leads_to = component
                .properties
                .get("action")
                .and_then(|value| value.as_str())
                .and_then(|action| action.strip_prefix("screen:"));
            leads_to.is_none_or(|screen| {
                !BEFORE_A_SESSION.contains(&screen)
                    || (a_door_the_product_opens(screen)
                        && !product().surface(screen).is_ok_and(|door| door == text))
            })
        });
    }
    if !before_a_session(&def.surface) {
        let ctx = ctx.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
        // A screen that reads nothing still belongs to its module. Without
        // this, a card with no query was drawn for a person narrowed away
        // from that module, while the explainer said they could not open it.
        let module = xlarge_platform::entitlement::module_of(&def.surface);
        if !xlarge_platform::entitlement::is_platform(module) && !ctx.may_use(&def.surface) {
            let code = if ctx.workspace_has(module) {
                "entitlement.not_for_this_person"
            } else {
                "entitlement.not_enabled"
            };
            return Err(AppError::forbidden(code).with("module", module).into());
        }
        let mut left_off = std::collections::HashSet::new();
        let owner_access = |props: &mut toml::Table| {
            props
                .remove(xlarge_catalog::surface::OWNER_ONLY)
                .and_then(|v| v.as_bool())
                != Some(true)
                || ctx.administers_workspace()
        };
        for component in &mut def.components {
            // Keep the values of an owner-only detail. The ordinary
            // read-only pass below strips its editors and their pickers.
            if !component.properties.contains_key("update")
                && !owner_access(&mut component.properties)
            {
                left_off.insert(component.id.clone());
                continue;
            }
            // A request in words (spec 033) is the door's, not the registry's:
            // anybody signed in may ask, under a set they lent.
            let submit = component
                .properties
                .get("submit")
                .and_then(|v| v.as_str())
                .filter(|submit| *submit != xlarge_platform::agents::ASK);
            let action = component.properties.get("action").and_then(|v| v.as_str());
            if let Some(submit) = submit {
                let refused = match xlarge_catalog::screen_of(submit) {
                    // A form that opens a screen with what it holds — the
                    // period a screen is read for (spec 038) — is theirs
                    // when the screen is.
                    Some(screen) => (!crate::shell::may_open(ctx, &api.registry, screen))
                        .then(|| AppError::forbidden("action.not_allowed").with("action", submit)),
                    None => api.registry.authorize(ctx, submit).err(),
                };
                if let Some(refused) = refused {
                    if def.query.is_none() {
                        return Err(refused.into());
                    }
                    left_off.insert(component.id.clone());
                }
            }
            // A button's action, when it is an action and not a screen.
            if let Some(action) = action
                && api.registry.get(action).is_ok()
                && api.registry.authorize(ctx, action).is_err()
            {
                left_off.insert(component.id.clone());
            }
            // Giving and taking stay the owner's, even while a delegation
            // lets the manager do what an owner may (spec 149). `authorize`
            // allows the call, and the handler answers
            // `identity.delegation_cannot_grant`; the screen does not offer
            // the control.
            if submit.or(action).is_some_and(|name| {
                matches!(
                    name,
                    "identity.delegate" | "identity.recall" | "identity.give" | "identity.take"
                )
            }) && ctx.principal().delegation.is_some()
            {
                left_off.insert(component.id.clone());
            }
            // A button to a screen this person may not open (spec 081): the
            // owner's menu order is a button on a screen a manager reads, and
            // led a manager to a padlock. As a row that leads to one is a row
            // to read, below.
            if let Some(screen) = action.and_then(xlarge_catalog::screen_of)
                && component.component_type == xlarge_catalog::component::BUTTON
                && !crate::shell::may_open(ctx, &api.registry, screen)
            {
                left_off.insert(component.id.clone());
            }
        }
        // A picker filled from a module this workspace does not have (spec
        // 081): a module may use another only where the workspace has it, as
        // a quote offers a test panel where the laboratory's methods are on.
        // A form that cannot be sent without the picker is left off whole,
        // and an optional picker alone. Asked of the workspace, not of the
        // person: a narrowed person's pickers are as spec 037 left them.
        for component in &def.components {
            let Some(from) = component
                .properties
                .get("from")
                .and_then(|value| value.as_str())
            else {
                continue;
            };
            let module = xlarge_platform::entitlement::module_of(from);
            if xlarge_platform::entitlement::is_platform(module) || ctx.workspace_has(module) {
                continue;
            }
            let required = required_picker(&component.properties);
            let form = component.parent.as_deref().filter(|parent| {
                def.components.iter().any(|other| {
                    other.id == *parent && other.component_type == xlarge_catalog::component::FORM
                })
            });
            match form {
                Some(form) if required => left_off.insert(form.to_string()),
                _ => left_off.insert(component.id.clone()),
            };
        }
        omit(&mut def, left_off);
        // A detail whose values this person may not correct is read like any
        // other (spec 009): the action and every row's box are taken off it,
        // so nothing on it is drawn as a thing to click and no picker is
        // filled for a box nobody will open. What they send anyway is still
        // refused at the door.
        for component in &mut def.components {
            let can_edit = owner_access(&mut component.properties);
            let Some(update) = component
                .properties
                .get("update")
                .and_then(|value| value.as_str())
            else {
                continue;
            };
            if can_edit && api.registry.authorize(ctx, update).is_ok() {
                continue;
            }
            component.properties.remove("update");
            if let Some(toml::Value::Array(rows)) = component.properties.get_mut("rows") {
                for row in rows.iter_mut().filter_map(toml::Value::as_table_mut) {
                    row.remove("edit");
                }
            }
        }
        // A row that leads to a screen this person may not open is a row to
        // read, not one to click: the directory leads an owner to a card, and
        // everybody else to a padlock they were never meant to meet.
        for component in &mut def.components {
            if let Some(toml::Value::Array(buttons)) = component.properties.get_mut("buttons") {
                buttons.retain(|button| {
                    button
                        .get("action")
                        .and_then(toml::Value::as_str)
                        .is_some_and(|action| api.registry.authorize(ctx, action).is_ok())
                });
            }
            let leads_to = component
                .properties
                .get("row_action")
                .and_then(|value| value.as_str())
                .and_then(xlarge_catalog::screen_of)
                .map(str::to_string);
            if let Some(screen) = leads_to
                && !crate::shell::may_open(ctx, &api.registry, &screen)
            {
                component.properties.remove("row_action");
            }
        }
        // A card dragged to another column calls the record's own action
        // (spec 178). Somebody who may not call it still sees the board.
        // What they send anyway is still refused at the door.
        for component in &mut def.components {
            let Some(move_to) = component
                .properties
                .get("move")
                .and_then(|value| value.as_str())
                .map(str::to_string)
            else {
                continue;
            };
            if api.registry.authorize(ctx, &move_to).is_err() {
                component.properties.remove("move");
            }
        }
    }

    let mut data = given;
    // The owner's note on this module's screens (spec 131), at the top of
    // each, for whom it is for.
    if let Some(ctx) = ctx
        && !before_a_session(&def.surface)
        && let Some(note) = xlarge_platform::notes::shown(
            ctx,
            xlarge_platform::entitlement::module_of(&def.surface),
        )
        .await?
        && let Some(root) = def
            .components
            .iter()
            .position(|component| component.parent.is_none())
    {
        data.insert(NOTE.into(), serde_json::json!({ "text": note.text }));
        let mut properties = toml::Table::new();
        properties.insert("text".into(), toml::Value::String(format!("/{NOTE}/text")));
        properties.insert("tone".into(), toml::Value::String("info".into()));
        let parent = def.components[root].id.clone();
        def.components.insert(
            root + 1,
            xlarge_catalog::ComponentDef {
                id: NOTE.into(),
                component_type: xlarge_catalog::component::TEXT.into(),
                parent: Some(parent),
                properties,
            },
        );
    }
    // The owner looking without changing (spec 131): said at the top of
    // every screen, with the way back, because a screen without its buttons
    // otherwise looks like a fault.
    if let Some(ctx) = ctx
        && ctx.principal().view_only
        && let Some(root) = def
            .components
            .iter()
            .position(|component| component.parent.is_none())
    {
        let parent = def.components[root].id.clone();
        let mut says = toml::Table::new();
        says.insert(
            "code".into(),
            toml::Value::String("shell.text.view_only".into()),
        );
        let mut back = toml::Table::new();
        back.insert(
            "label".into(),
            toml::Value::String("shell.action.change_again".into()),
        );
        back.insert(
            "action".into(),
            toml::Value::String(xlarge_platform::registry::CHANGE_AGAIN.into()),
        );
        back.insert(
            "after".into(),
            toml::Value::String(format!("{}{}", xlarge_catalog::SCREEN, def.surface)),
        );
        back.insert("icon".into(), toml::Value::String("check".into()));
        for (at, (id, kind, properties)) in [
            ("_view_only", xlarge_catalog::component::TEXT, says),
            ("_change_again", xlarge_catalog::component::BUTTON, back),
        ]
        .into_iter()
        .enumerate()
        {
            def.components.insert(
                root + 1 + at,
                xlarge_catalog::ComponentDef {
                    id: id.into(),
                    component_type: kind.into(),
                    parent: Some(parent.clone()),
                    properties,
                },
            );
        }
    }
    // A trial (spec 145): every page says how many days are left. Buying
    // opens the subscription screen, where the three boxes sit in front
    // of the pay button (spec 171). Drawn after the button strip, so the
    // link is not taken off a page the person may not change.
    if let Some(ctx) = ctx
        && let Ok(Some(plan)) =
            xlarge_platform::plan::of(&ctx.platform().await?, ctx.tenant().as_str()).await
        && matches!(plan.plan.as_str(), "standart" | "kurumsal")
        && let Some(ends) = plan.trial_ends.as_deref()
        && let Some(left) = xlarge_platform::plan::days_between(&ctx.today().to_string(), ends)
        && left >= 0
        && let Some(root) = def
            .components
            .iter()
            .position(|component| component.parent.is_none())
    {
        data.insert(TRIAL.into(), serde_json::json!({ "days": left }));
        let parent = def.components[root].id.clone();
        let mut says = toml::Table::new();
        // One day is "1 day", not "1 days". Turkish does not change here;
        // English and German do, so the code is the singular one.
        let code = if left == 1 {
            "shell.text.trial.one"
        } else {
            "shell.text.trial"
        };
        says.insert("code".into(), toml::Value::String(code.into()));
        let mut params = toml::Table::new();
        params.insert("days".into(), toml::Value::String("/_trial/days".into()));
        says.insert("params".into(), toml::Value::Table(params));
        let mut buy = toml::Table::new();
        buy.insert(
            "label".into(),
            toml::Value::String("shell.action.buy".into()),
        );
        buy.insert(
            "action".into(),
            toml::Value::String("screen:workspace.subscription".into()),
        );
        for (at, (id, kind, properties)) in [
            ("_trial_days", xlarge_catalog::component::TEXT, says),
            ("_trial_buy", xlarge_catalog::component::BUTTON, buy),
        ]
        .into_iter()
        .enumerate()
        {
            def.components.insert(
                root + 1 + at,
                xlarge_catalog::ComponentDef {
                    id: id.into(),
                    component_type: kind.into(),
                    parent: Some(parent.clone()),
                    properties,
                },
            );
        }
    }
    // A screen read for a period (spec 038): the one it was asked for — a
    // preset, or two days — on the workspace's own today, handed to every
    // read on it and kept where the screen's choice of period can show it.
    let period = match (&def.period, ctx) {
        (Some(opens_on), Some(ctx)) => Some(period_asked(about, opens_on, ctx)?),
        _ => None,
    };
    if let Some(period) = &period {
        data.insert(xlarge_catalog::PERIOD.into(), period.clone());
    }
    // A screen that follows its record says what to follow (spec 032): the
    // record as `table:id` and the read that reads it, for the client to open
    // the follow stream with. Only a record a module lets somebody follow
    // through this very read; a screen that says it follows anything else is
    // a build mistake, said as one.
    if def.follows
        && ctx.is_some()
        && let (Some(query), Some(id)) = (&def.query, about.get("id").and_then(|v| v.as_str()))
    {
        let Some(table) = followable(api)?
            .iter()
            .find(|f| f.reads.iter().any(|read| read == &query.action))
            .map(|f| f.table.clone())
        else {
            tracing::error!(surface = %name, "a screen follows a record nobody may follow");
            return Err(AppError::internal("surface.follows_nothing").into());
        };
        let record = if id.contains(':') {
            id.to_string()
        } else {
            format!("{table}:{id}")
        };
        // What it saw, for the stream to compare (spec 140). A read refused
        // here is refused again when the stream opens; no `seen`, no
        // comparison. None for an outside agent: it is a digest of the answer
        // before the mask, and a guess could be checked against it.
        let seen = match ctx {
            Some(ctx) if agent.is_none() => {
                follow_seen(api, ctx, &record, &query.action).await.ok()
            }
            _ => None,
        };
        data.insert(
            xlarge_catalog::FOLLOW.into(),
            serde_json::json!({ "record": record, "read": query.action, "seen": seen }),
        );
    }
    // Where in the data model the answers of this screen's reads landed.
    let mut masked = std::collections::HashSet::new();
    // Where each list on this screen stopped, and what to ask to go on: the
    // action, what it was asked with, and the cursor. One entry per list,
    // keyed by where its rows landed, so a second list cannot take the first
    // one's place.
    let mut more = serde_json::Map::new();
    // How each list on this screen was asked for, by where its rows land: a
    // list that can be searched is asked again the same way with what was
    // typed (spec 008).
    let mut asked_by: std::collections::HashMap<String, (String, serde_json::Value)> =
        std::collections::HashMap::new();
    // What the screen's own list was narrowed to when it was opened, if it was.
    let mut searched_for: Option<(String, String)> = None;
    // An optional list filter declared by the primary query applies to
    // its companion reads too. A record screen still requires its id.
    let filter = def
        .query
        .as_ref()
        .and_then(|query| query.about.as_ref())
        .filter(|_| def.about.is_none())
        .and_then(|key| about.get(key)?.as_str().map(|value| (key, value)));
    if let Some(query) = &def.query {
        // A screen that shows rows is a screen that reads them, so it needs a
        // session exactly as much as the action behind it does.
        let ctx = ctx.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
        // What the screen was opened **about**, and then what it may show at
        // once. A list screen is opened about nothing and asks for a page; a
        // screen about one thing — the refused rows of one import, the tests
        // of one sample — is opened from a table row, which sends that row's
        // id, and the action behind it is asked about that id under the name
        // the screen says it reads (`about = "job"`). Without this a screen
        // could only ever ask a question with no subject, so a row had nowhere
        // to lead and a detail screen could not be written at all.
        //
        // The one named field and nothing else: merging whatever the screen
        // was opened with would let a caller put fields of their choosing into
        // an action that never expected them.
        let mut input = serde_json::Map::new();
        if let Some(field) = &def.about {
            let subject = about.get("id").cloned().ok_or_else(|| {
                AppError::new("surface.needs_a_subject")
                    .with("surface", name)
                    .on_field("id")
            })?;
            input.insert(field.clone(), subject);
        }
        if let Some((key, value)) = filter {
            input.insert(key.clone(), serde_json::json!(value));
        }
        if let Some(size) = query.page_size {
            input.insert("limit".into(), serde_json::json!(size));
        }
        if let Some(period) = &period {
            input.insert("period".into(), period.clone());
        }
        // The ledger a report was opened for (spec 204): only the two fixed
        // kinds travel, and only a screen whose read asks for `ledger` uses
        // it. A screen opened without one reads the backend's VUK default.
        if let Some(ledger) = about
            .get("ledger")
            .and_then(serde_json::Value::as_str)
            .filter(|ledger| matches!(*ledger, "VUK" | "TFRS_IFRS"))
        {
            input.insert("ledger".into(), serde_json::json!(ledger));
        }
        for (name, value) in query.with.iter().flatten() {
            input.insert(
                name.clone(),
                serde_json::to_value(value).unwrap_or_default(),
            );
        }
        // A YerlyBot open (spec 150). The token is what the server minted
        // after it resolved the reference. A partner id posted with the
        // screen is not copied: the list's action reads the token and
        // binds the id, and a posted id with no open does not filter.
        if let Some(token) = about.get("open").and_then(serde_json::Value::as_str)
            && !token.is_empty()
            && !def.open.is_empty()
        {
            input.insert("open".into(), serde_json::json!(token));
        }
        // Asked for from the palette with what was typed (spec 008): a list
        // whose rows lead nowhere of their own opens narrowed to it, its box
        // holding the words. Only a list with a box, which answers `query`
        // by the module contract; a screen that has none is opened whole.
        let typed = about
            .get("query")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|typed| !typed.is_empty())
            .filter(|_| searches(&def, query.key()));
        asked_by.insert(
            query.key().to_string(),
            (
                query.action.clone(),
                serde_json::Value::Object(input.clone()),
            ),
        );
        if let Some(typed) = typed {
            input.insert("query".into(), serde_json::json!(typed));
            searched_for = Some((query.key().to_string(), typed.to_string()));
        }
        let input = serde_json::Value::Object(input);
        let result = answered(api, ctx, &query.action, input.clone(), agent).await?;
        // A list action answers with rows and a cursor; anything else is used
        // as it comes.
        data.insert(
            query.key().to_string(),
            list_answer(&def, query.key(), &result),
        );
        masked.insert(query.key().to_string());
        // The cursor used to sit at the root of the model under `nextCursor`,
        // where no line of the client read it and a second list would have
        // overwritten it.
        if let Some(cursor) = result.get("nextCursor").filter(|cursor| !cursor.is_null()) {
            more.insert(
                query.key().to_string(),
                serde_json::json!({
                    "action": query.action,
                    "input": input,
                    "cursor": cursor,
                }),
            );
        }
    }

    // What else a screen about one record reads (spec 007): each read about
    // the same subject, under the name its own action reads it by, landing
    // under its own key. A read this person may not make takes what it would
    // have filled off the screen, rather than refusing the whole of it: a
    // colleague who may not read results still sees the sample, as a
    // read-only colleague still sees a screen whose forms they may not use.
    let mut refused: Vec<String> = Vec::new();
    if !def.reads.is_empty() {
        let ctx = ctx.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
        for read in &def.reads {
            if api.registry.authorize(ctx, &read.action).is_err() {
                refused.push(read.key().to_string());
                continue;
            }
            let mut input = serde_json::Map::new();
            if let Some(field) = read.about.as_ref().or(def.about.as_ref()) {
                let subject = about.get("id").cloned().ok_or_else(|| {
                    AppError::new("surface.needs_a_subject")
                        .with("surface", name)
                        .on_field("id")
                })?;
                input.insert(field.clone(), subject);
            }
            if let Some((key, value)) = filter {
                input.insert(key.clone(), serde_json::json!(value));
            }
            if let Some(size) = read.page_size {
                input.insert("limit".into(), serde_json::json!(size));
            }
            if let Some(period) = &period {
                input.insert("period".into(), period.clone());
            }
            for (name, value) in read.with.iter().flatten() {
                input.insert(
                    name.clone(),
                    serde_json::to_value(value).unwrap_or_default(),
                );
            }
            let input = serde_json::Value::Object(input);
            asked_by.insert(read.key().to_string(), (read.action.clone(), input.clone()));
            // A read whose own rule refuses this person about this record — a
            // record's history or conversation, for somebody narrowed away
            // from a module it belongs to (specs 008, 077) — leaves its part
            // of the screen out, as a read they are not authorised for does,
            // rather than taking the whole screen with it.
            let result = match answered(api, ctx, &read.action, input.clone(), agent).await {
                Ok(result) => result,
                Err(err) if err.status == 403 => {
                    refused.push(read.key().to_string());
                    continue;
                }
                Err(err) => return Err(err.into()),
            };
            // A read that says what to follow (spec 077: a record's
            // conversation, whose next message the screen should hear of),
            // on a screen that follows nothing of its own, and only something
            // this build lets somebody follow through the read it names.
            if let Some(follow) = result.get("follow")
                && !data.contains_key(xlarge_catalog::FOLLOW)
                && let (Some(record), Some(through)) = (
                    follow.get("record").and_then(|v| v.as_str()),
                    follow.get("read").and_then(|v| v.as_str()),
                )
                && xlarge_platform::follow::find(followable(api)?, record, through).is_some()
            {
                let seen = match agent {
                    None => follow_seen(api, ctx, record, through).await.ok(),
                    Some(_) => None,
                };
                let mut follow = follow.clone();
                if let Some(follow) = follow.as_object_mut() {
                    follow.insert("seen".into(), serde_json::json!(seen));
                }
                data.insert(xlarge_catalog::FOLLOW.into(), follow);
            }
            data.insert(
                read.key().to_string(),
                list_answer(&def, read.key(), &result),
            );
            masked.insert(read.key().to_string());
            if let Some(cursor) = result.get("nextCursor").filter(|cursor| !cursor.is_null()) {
                more.insert(
                    read.key().to_string(),
                    serde_json::json!({
                        "action": read.action,
                        "input": input,
                        "cursor": cursor,
                    }),
                );
            }
        }
        if !refused.is_empty() {
            // What reads from a refused key, and everything inside it.
            let reads_refused = |component: &xlarge_catalog::surface::ComponentDef| {
                ["rows", "record"].iter().any(|property| {
                    component
                        .properties
                        .get(*property)
                        .and_then(|value| value.as_str())
                        .and_then(|path| path.trim_start_matches('/').split('/').next())
                        .is_some_and(|key| refused.iter().any(|gone| gone == key))
                })
            };
            let gone = def
                .components
                .iter()
                .filter(|c| reads_refused(c))
                .map(|c| c.id.clone())
                .collect();
            omit(&mut def, gone);
        }
    }

    // A record picker's rows, before the screen goes out. A dropdown filled
    // after the fact is a dropdown that is empty when somebody opens it, and
    // the rows come from the module that owns them — this one has no copy and
    // is not allowed one (contract rule 10).
    //
    // A refused list supplies no rows. A code field can still accept the
    // code directly. The write checks the submitted value as usual.
    //
    // A picker is a page like any other list, and it says where it stopped for
    // the same reason a table does. It used to ask for the largest page there
    // is and throw the cursor away, which is not "the first two hundred rows,
    // and here is how to get the rest" but "these are all the rows there are":
    // in a workspace with twenty thousand products the two-hundred-and-first
    // could not be chosen on any screen, ever, and the dropdown looked whole.
    for picker in def.pickers() {
        if data.contains_key(&picker.key) || refused.contains(&picker.key) {
            continue;
        }
        let ctx = ctx.ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
        // The largest page anybody may ask for, because a dropdown that is one
        // page short of complete is worse than one that is many.
        let input = serde_json::json!({ "limit": xlarge_platform::page::MAX_LIMIT });
        let result = match answered(api, ctx, &picker.from, input.clone(), agent).await {
            Ok(result) => result,
            Err(err) if err.status == 403 => {
                refused.push(picker.key);
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        let rows = result.get("rows").cloned().unwrap_or(result.clone());
        data.insert(picker.key.clone(), rows);
        masked.insert(picker.key.clone());
        if let Some(cursor) = result.get("nextCursor").filter(|cursor| !cursor.is_null()) {
            more.insert(
                picker.key.clone(),
                serde_json::json!({
                    "action": picker.from,
                    "input": input,
                    "cursor": cursor,
                }),
            );
        }
    }

    refused_pickers(&mut def, &refused)?;
    if !more.is_empty() {
        data.insert(xlarge_catalog::MORE.into(), serde_json::Value::Object(more));
    }

    // A table that can be searched, or that a form narrows, is told how its
    // rows were asked for, so the client can ask the same list again with what
    // was typed. Nothing else about the query reaches the browser.
    let narrowed: Vec<String> = def
        .components
        .iter()
        .filter_map(|component| component.properties.get("filters"))
        .filter_map(|target| target.as_str().map(str::to_string))
        .collect();
    for component in &mut def.components {
        let searched = matches!(
            component.properties.get("search"),
            Some(toml::Value::Boolean(true))
        );
        if component.component_type != xlarge_catalog::component::TABLE
            || !(searched || narrowed.contains(&component.id))
        {
            continue;
        }
        let key = component
            .properties
            .get("rows")
            .and_then(|rows| rows.as_str())
            .and_then(|rows| rows.trim_start_matches('/').split('/').next())
            .unwrap_or_default()
            .to_string();
        if let Some((action, input)) = asked_by.get(&key)
            && let Some(input) = toml_of(input)
        {
            component
                .properties
                .insert("search_action".into(), toml::Value::String(action.clone()));
            component.properties.insert("search_input".into(), input);
        }
        if let Some((narrowed, typed)) = &searched_for
            && *narrowed == key
        {
            component
                .properties
                .insert("search_text".into(), toml::Value::String(typed.clone()));
        }
    }

    // A table whose rows are one list — `/leads`, not `/project/items` — is
    // told which list that was, so the client can group it through the same
    // read (spec 178). A nested array is not a list action.
    for component in &mut def.components {
        if component.component_type != xlarge_catalog::component::TABLE {
            continue;
        }
        let Some(path) = component
            .properties
            .get("rows")
            .and_then(|rows| rows.as_str())
        else {
            continue;
        };
        let path = path.trim_start_matches('/');
        if path.is_empty() || path.contains('/') {
            continue;
        }
        // A vertical can supply result columns that another leaves out.
        // A present field with an empty value still has a column.
        let request = asked_by.get(path);
        let list = data.get(path);
        let nested = list.and_then(|value| value.get("rows"));
        let binding = nested.map(|_| format!("/{path}/rows"));
        if let Some(rows) = nested.or(list).and_then(|value| value.as_array())
            && let Some(columns) = component
                .properties
                .get_mut("columns")
                .and_then(|v| v.as_array_mut())
        {
            columns.retain(|column| {
                column.get("omit_if_absent").and_then(|v| v.as_bool()) != Some(true)
                    || column
                        .get("field")
                        .and_then(|v| v.as_str())
                        .is_some_and(|field| rows.iter().any(|row| row.get(field).is_some()))
            });
        }
        if let Some(binding) = binding {
            component
                .properties
                .insert("rows".into(), toml::Value::String(binding));
        }
        if let Some((action, input)) = request
            && let Some(input) = toml_of(input)
        {
            component
                .properties
                .insert("list_action".into(), toml::Value::String(action.clone()));
            component.properties.insert("list_input".into(), input);
        }
    }

    // A picker filled by one of the screen's reads is told what that read was
    // asked with, as a table is, so what somebody types into its box asks the
    // same list about the same record rather than about nothing (Yerly,
    // 2026-10-12: a picker of what may be ordered on one order lost the order
    // at the first letter typed).
    for component in &mut def.components {
        if component.component_type != xlarge_catalog::component::FIELD {
            continue;
        }
        let Some(from) = component
            .properties
            .get("from")
            .and_then(|from| from.as_str())
            .map(str::to_string)
        else {
            continue;
        };
        if let Some((_, input)) = asked_by.get(&from)
            && let Some(input) = toml_of(input)
        {
            component.properties.insert("search_input".into(), input);
        }
    }

    if agent.is_some() {
        all_masked(&data, &masked)?;
    }
    let mut model = serde_json::Value::Object(data);
    crate::shell::finish_dashboard(&def, &mut model);
    Ok(def
        .to_messages(model)
        .into_iter()
        .map(Envelope::new)
        .collect())
}

/// A plain list keeps its array. If a screen also binds fields beside the
/// rows, keep exactly those names, including absent ones so a later search
/// can fill or clear them without copying the whole action response.
fn list_answer(def: &SurfaceDef, key: &str, result: &serde_json::Value) -> serde_json::Value {
    let Some(rows) = result.get("rows") else {
        return result.clone();
    };
    let prefix = format!("/{key}/");
    let mut fields = serde_json::Map::new();
    let mut include = |path: &str| {
        if let Some(rest) = path.strip_prefix(&prefix)
            && let Some(name) = rest.split('/').next()
            && !name.is_empty()
            && name.parse::<usize>().is_err()
        {
            fields.insert(name.to_owned(), result[name].clone());
        }
    };
    for component in &def.components {
        for (prop, value) in &component.properties {
            if let Some(path) = value.as_str()
                && xlarge_catalog::binds(
                    &component.component_type,
                    &xlarge_catalog::surface::camel_case(prop),
                )
            {
                include(path);
            }
            if prop == "default"
                && let Some(default) = value.as_table()
            {
                for name in ["saved", "company", "path"] {
                    if let Some(path) = default.get(name).and_then(toml::Value::as_str) {
                        include(path);
                    }
                }
            }
        }
    }
    if fields.is_empty() {
        return rows.clone();
    }
    fields.insert("rows".into(), rows.clone());
    serde_json::Value::Object(fields)
}

fn required_picker(props: &toml::Table) -> bool {
    props
        .get("checks")
        .and_then(toml::Value::as_array)
        .is_some_and(|checks| checks.iter().any(|c| c.as_str() == Some("required")))
}

/// A dialog's opening button belongs to its form. Drop the whole subtree.
fn omit(def: &mut SurfaceDef, mut gone: std::collections::HashSet<String>) {
    while !gone.is_empty() {
        let before = gone.len();
        for c in &def.components {
            if c.parent
                .as_ref()
                .is_some_and(|parent| gone.contains(parent))
            {
                gone.insert(c.id.clone());
            }
        }
        if gone.len() == before {
            def.components.retain(|c| !gone.contains(&c.id));
            break;
        }
    }
}

fn typed_choice(props: &toml::Table) -> bool {
    props.get("input").and_then(toml::Value::as_str) == Some("record")
        && matches!(
            props.get("value").and_then(toml::Value::as_str),
            Some("code" | "key" | "sku" | "email" | "iban")
        )
}

fn as_text(props: &mut toml::Table) {
    props.insert("input".into(), "text".into());
    for key in ["from", "show", "value", "search_input", "option_prefix"] {
        props.remove(key);
    }
}

fn refused_pickers(def: &mut SurfaceDef, refused: &[String]) -> Result<(), AppError> {
    let denied = |props: &toml::Table| {
        props
            .get("from")
            .and_then(toml::Value::as_str)
            .is_some_and(|from| refused.iter().any(|key| key == from))
    };
    let mut omitted = Vec::new();
    for component in &mut def.components {
        let props = &mut component.properties;
        let accepts_code = props
            .remove(xlarge_catalog::surface::ACCEPTS_CODE)
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let input = props.get("input").and_then(toml::Value::as_str);
        if denied(props) && matches!(input, Some("record" | "records")) {
            if typed_choice(props) || (input == Some("record") && accepts_code) {
                as_text(props);
            } else {
                omitted.push(component.id.clone());
            }
        }
        if let Some(toml::Value::Array(rows)) = props.get_mut("rows") {
            for row in rows.iter_mut().filter_map(toml::Value::as_table_mut) {
                if let Some(edit) = row.get_mut("edit").and_then(toml::Value::as_table_mut)
                    && denied(edit)
                {
                    if typed_choice(edit) {
                        as_text(edit);
                    } else {
                        row.remove("edit");
                    }
                }
            }
        }
    }
    let mut forms = std::collections::HashSet::new();
    for id in omitted {
        let mut target = id.as_str();
        while let Some(component) = def.components.iter().find(|c| c.id == target) {
            if matches!(
                component.component_type.as_str(),
                xlarge_catalog::component::FORM | xlarge_catalog::component::WIZARD
            ) {
                break;
            }
            let Some(parent) = &component.parent else {
                break;
            };
            target = parent;
        }
        forms.insert(target.to_owned());
    }
    omit(def, forms);
    if !refused.is_empty() && def.components.is_empty() {
        return Err(AppError::forbidden("screen.refused"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_carries_only_the_other_fields_the_screen_reads() {
        use serde_json::json;
        let def = SurfaceDef::parse(include_str!(
            "../../../modules/accounting/surfaces/balance_sheet.toml"
        ))
        .unwrap();
        let answer = json!({"rows":[1], "firstMonth":"07", "company":"south", "differences":[2],
            "excluded":[], "excludedCount":0, "nextCursor":"later", "internal":"private"});
        assert_eq!(
            list_answer(&def, "sheet", &answer),
            json!({"rows":[1], "firstMonth":"07",
            "company":"south","differences":[2],"excluded":[],"excludedCount":0})
        );
        assert_eq!(list_answer(&def, "other", &answer), json!([1]));
    }

    #[test]
    fn a_rule_table_key_can_be_typed_without_listing_rules() {
        let mut def = SurfaceDef::parse(
            r#"
            surface = "example.form"
            title = "example.form"
            profile = "full"
            [[components]]
            id = "root"
            type = "Form"
            submit = "example.add"
            [[components]]
            id = "rule"
            type = "Field"
            field = "rule"
            parent = "root"
            input = "record"
            from = "rules.tables"
            value = "key"
            show = "name"
        "#,
        )
        .unwrap();
        refused_pickers(&mut def, &["rules.tables".into()]).unwrap();
        let rule = &def.components[1].properties;
        assert_eq!(rule["input"].as_str(), Some("text"));
        assert!(!rule.contains_key("from"));
    }

    #[test]
    fn refused_multiple_choices_remove_only_their_form() {
        let mut def = SurfaceDef::parse(
            r#"
            surface = "example.form"
            title = "example.form"
            profile = "full"
            [[components]]
            id = "root"
            type = "Card"
            [[components]]
            id = "add"
            type = "Form"
            dialog = true
            parent = "root"
            submit = "example.add"
            [[components]]
            id = "line"
            type = "Card"
            parent = "add"
            [[components]]
            id = "tags"
            parent = "line"
            type = "Field"
            field = "tags"
            input = "records"
            from = "example.tags"
            show = "name"
            value = "id"
            [[components]]
            id = "other"
            type = "Form"
            parent = "root"
            submit = "example.other"
        "#,
        )
        .unwrap();
        for required in [false, true] {
            if required {
                def.components[3]
                    .properties
                    .insert("checks".into(), toml::Value::Array(vec!["required".into()]));
            }
            let mut screen = def.clone();
            refused_pickers(&mut screen, &["example.tags".into()]).unwrap();
            assert_eq!(
                screen
                    .components
                    .iter()
                    .map(|c| c.id.as_str())
                    .collect::<Vec<_>>(),
                ["root", "other"]
            );
        }
    }

    /// What no read answered cannot be masked, so an outside agent is refused
    /// the screen; what the door says itself and what came through the mask
    /// are no reason to.
    #[test]
    fn a_screen_holding_what_was_not_masked_is_refused_to_an_agent() {
        let masked = std::collections::HashSet::from(["run".to_string()]);
        let mut data = serde_json::Map::new();
        data.insert("run".into(), serde_json::json!({ "gross": "[masked]" }));
        for key in THE_DOOR_S {
            data.insert(key.into(), serde_json::json!({}));
        }
        assert!(all_masked(&data, &masked).is_ok());
        data.insert("wages".into(), serde_json::json!([{ "gross": "40000" }]));
        let refused = all_masked(&data, &masked).expect_err("refused");
        assert_eq!(refused.code, "screen.refused");
        assert_eq!(refused.status, 403);
    }
}
