//! The health check, the dictionary, a screen at the door, and what a printed page says of it.

use super::*;

/// `ok` when the server can serve, and 503 when it cannot (`health`).
///
/// An index this process saw in `error` makes the answer `degraded` before the
/// `ok` (spec 139), and its name goes to the log rather than to the public
/// answer. It is still `ok`, and `xlarge-server health` still passes: an ordinary
/// index in error makes a list read its table, slower and still right, and the
/// next boot that sends its file builds it again; a UNIQUE one in error stops
/// the boot that finds it. A watchdog that restarted the server for it would
/// only start that rebuild sooner, over and over.
pub async fn health(State(api): State<Api>) -> (StatusCode, String) {
    let outcome = crate::health::prove(
        &crate::health::Database(&api.db),
        &crate::health::Folder(api.files.volume()),
        crate::health::min_free(),
        crate::health::PROBE_TIMEOUT,
    )
    .await;
    match outcome {
        crate::health::Outcome::Ready => {
            // If the registry cannot answer, keep reporting the known failures.
            let _ = tokio::time::timeout(
                crate::health::PROBE_TIMEOUT,
                xlarge_platform::index_build::forget_deleted(&api.db),
            )
            .await;
            let broken = xlarge_platform::index_build::in_error();
            if !broken.is_empty() {
                // The names are for the operator's log; the public answer
                // says only that something is degraded.
                tracing::warn!(indexes = %broken.join(", "), "an index is in error");
            }
            (StatusCode::OK, healthy(&broken))
        }
        crate::health::Outcome::Down(sentence) => {
            (StatusCode::SERVICE_UNAVAILABLE, sentence.to_string())
        }
    }
}

/// What a server that reaches its database answers: `ok`, after a `degraded`
/// line when an index is in `error`. The index names are logged, not returned.
/// `xlarge-server health` reads the last word.
pub(super) fn healthy(broken: &[String]) -> String {
    if broken.is_empty() {
        "ok".to_string()
    } else {
        "degraded\nok".to_string()
    }
}

/// The language registry (spec 210): every language this build knows, with
/// its tag, its name in itself, its direction and whether it ships, in the
/// order of `src/platform/languages.toml`. Anonymous and the same for every
/// workspace, so it is cached as a page's words are: a client reads it before
/// anybody signs in, to offer a language.
pub async fn languages() -> Response {
    let languages: Vec<serde_json::Value> = xlarge_platform::i18n::registry()
        .locales()
        .iter()
        .map(|locale| {
            serde_json::json!({
                "tag": locale.tag,
                "endonym": locale.endonym,
                "direction": locale.direction.as_str(),
                "status": locale.status.as_str(),
            })
        })
        .collect();
    let mut response = Json(serde_json::json!({ "languages": languages })).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("public, max-age=3600"),
    );
    response
}

/// The API document, built from the registry rather than written by hand.
pub async fn openapi(State(api): State<Api>) -> Json<serde_json::Value> {
    Json(api.registry.openapi())
}

/// Every module's dictionary for one language, merged. Codes in, text out.
///
/// With `?screen=<name>`, only what that screen needs: the shell's words and
/// its module's. A name this build does not serve answers the whole
/// dictionary, so a product with screens of its own misses no label (spec 170).
pub async fn dictionary(
    State(api): State<Api>,
    headers: HeaderMap,
    Path(language): Path<String>,
    Query(scope): Query<DictionaryScope>,
) -> Result<Response, ApiError> {
    let screen = scope.screen.as_deref();
    let value = product().dictionary_for(&language, screen)?;
    let shared = screen
        .map(|name| product().screens_sharing(name))
        .unwrap_or_default();
    let (value, private) = saved_words(&api, &headers, &language, value).await?;
    words(value, &shared, private)
}

/// The same answer on the path, for a caller that finds a named segment
/// easier than a query: `GET /api/v1/i18n/tr/partners.list`.
pub async fn dictionary_for_screen(
    State(api): State<Api>,
    headers: HeaderMap,
    Path((language, screen)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let value = product().dictionary_for(&language, Some(&screen))?;
    let (value, private) = saved_words(&api, &headers, &language, value).await?;
    words(value, &product().screens_sharing(&screen), private)
}

/// A workspace's imported words replace the shipped ones and never add a key
/// (spec 195). No file, and the answer stays the public dictionary.
async fn saved_words(
    api: &Api,
    headers: &HeaderMap,
    language: &str,
    mut value: serde_json::Value,
) -> Result<(serde_json::Value, bool), ApiError> {
    let Ok(tenant) = api.served.workspace_of(headers) else {
        return Ok((value, false));
    };
    let saved = xlarge_platform::po::load_overrides(&api.files, &tenant, language).await?;
    let private = xlarge_platform::po::merge_overrides(&mut value, &saved);
    Ok((value, private))
}

#[derive(serde::Deserialize)]
pub struct DictionaryScope {
    /// The screen about to be drawn. Missing, the whole dictionary.
    pub screen: Option<String>,
}

/// A dictionary answer. With no saved words it belongs to no workspace and a
/// browser may keep it for an hour. Saved words are that workspace's, so the
/// answer is private. The `x-xl-screens` header names the screens it already
/// carries, so a client opening the next one of the same module asks for nothing.
fn words(value: serde_json::Value, shared: &[&str], private: bool) -> Result<Response, ApiError> {
    let mut response = Json(value).into_response();
    let cache = if private {
        "private, no-store"
    } else {
        "public, max-age=3600"
    };
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static(cache),
    );
    if private {
        response.headers_mut().insert(
            axum::http::header::VARY,
            axum::http::HeaderValue::from_static("host"),
        );
    }
    let covered = if shared.is_empty() {
        "*".to_string()
    } else {
        shared.join(",")
    };
    if let Ok(value) = axum::http::HeaderValue::from_str(&covered) {
        response.headers_mut().insert("x-xl-screens", value);
    }
    Ok(response)
}

/// A screen: the module's definition, filled by the action the definition
/// names. No model is involved, and the messages are the same ones an agent
/// would send.
pub async fn surface(
    State(api): State<Api>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Json<Vec<Envelope<ServerMessage>>>, ApiError> {
    // A sign-in waiting for its second step has its own two screens (spec 031).
    if crate::second_step::screen_is_served(&name) {
        return Ok(Json(crate::second_step::draw(&api, &headers, &name).await?));
    }
    let ctx = context_of(&api, &headers).await.ok();
    // Opened about nothing: this route is the plain address of a screen.
    let given = at_the_door(&api, &headers, &name, ctx.as_ref()).await?;
    Ok(Json(
        drawn(&api, &name, ctx.as_ref(), &serde_json::json!({}), given).await?,
    ))
}

/// What the product shows a stranger on a door screen beyond its words: the
/// name on a workspace's single sign-on button (spec 074). Asked only for
/// the doors and only of somebody with no session.
pub(super) async fn at_the_door(
    api: &Api,
    headers: &HeaderMap,
    name: &str,
    ctx: Option<&Ctx>,
) -> Result<serde_json::Map<String, serde_json::Value>, ApiError> {
    if ctx.is_some() || !BEFORE_A_SESSION.contains(&name) {
        return Ok(serde_json::Map::new());
    }
    let tenant = api.served.workspace_of(headers)?;
    Ok(product().at_the_door(&api.db, &tenant).await?)
}

/// The screens a caller with no session may draw: the password door, the door
/// for somebody who has a code, and the page that sets a new password from a
/// mail. Each submits an action the product answers at the door
/// (`Product::is_door_action`), which is the other short list a test refuses
/// to let grow.
pub const BEFORE_A_SESSION: [&str; 3] = [
    "auth.sign-in",
    "auth.sign-in-with-code",
    "auth.reset-password",
];

/// Whether a screen is drawn with no session: the doors, and the product's
/// own front screen when it has one (spec 029).
pub fn before_a_session(name: &str) -> bool {
    BEFORE_A_SESSION.contains(&name)
        || crate::front_screen() == Some(name)
        // Drawn for a sign-in that waits for its second step, which is no
        // session (spec 031); `second_step::draw` asks for that sign-in first.
        || crate::second_step::screen_is_served(name)
}

/// Whether the product answers anything a door screen sends: a door it has no
/// way through is not a door to offer.
pub(super) fn a_door_the_product_opens(screen: &str) -> bool {
    product()
        .surface(screen)
        .ok()
        .and_then(|text| SurfaceDef::parse(text).ok())
        .is_some_and(|door| {
            door.components
                .iter()
                .filter_map(|component| component.properties.get("submit"))
                .filter_map(|submit| submit.as_str())
                .any(|submit| product().is_door_action(submit))
        })
}

/// A screen: the module's definition, filled by the action the definition
/// names.
pub async fn build_surface(
    api: &Api,
    name: &str,
    ctx: Option<&Ctx>,
    about: &serde_json::Value,
) -> Result<Vec<Envelope<ServerMessage>>, ApiError> {
    drawn(api, name, ctx, about, serde_json::Map::new()).await
}

/// `build_surface`, for an agent outside acting for this person: everything
/// the screen reads is shown as the tools show it, at the same level, and a
/// screen holding anything else is refused (spec 211 §6).
pub async fn build_surface_for_an_agent(
    api: &Api,
    name: &str,
    ctx: &Ctx,
    about: &serde_json::Value,
    level: xlarge_platform::agents::Level,
) -> Result<Vec<Envelope<ServerMessage>>, ApiError> {
    let given = serde_json::Map::new();
    drawn_for(api, name, Some(ctx), about, given, Some(level)).await
}

/// `build_surface`, with what the door already holds put in the data model
/// first: a second step's QR code and link (spec 031).
/// Where a screen holds its module's note (spec 131), and the id of the text
/// that shows it.
pub(super) const NOTE: &str = "_note";

/// Whether the door itself answers this by drawing the sign-in screen: no
/// session, a second step still owed, or an account that may not sign in.
pub(super) fn is_no_session(err: &AppError) -> bool {
    matches!(
        err.code.as_str(),
        "identity.no_session"
            | "identity.second_step_needed"
            | "identity.second_step_required"
            | "identity.disabled"
            | "identity.idle_locked"
    )
}

/// A printed page's last line: whose paper, what it is, who printed it and
/// when. The workspace first, because a page that leaves the building is read
/// by somebody who does not know whose it is.
pub fn footer(workspace: Option<&str>, title: &str, printed_by: &str, when: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(name) = workspace.map(str::trim).filter(|name| !name.is_empty()) {
        parts.push(name);
    }
    // Nobody printed a page the workspace itself sent — a report a signed
    // link opens or a mail carries — and it names nobody (spec 076).
    parts.extend(
        [title, printed_by, when]
            .into_iter()
            .filter(|part| !part.is_empty()),
    );
    parts.join(" \u{b7} ")
}

/// Whether a screen's list under `key` has a search box (spec 008).
pub fn searches(def: &SurfaceDef, key: &str) -> bool {
    def.components.iter().any(|component| {
        component.component_type == xlarge_catalog::component::TABLE
            && matches!(
                component.properties.get("search"),
                Some(toml::Value::Boolean(true))
            )
            && component
                .properties
                .get("rows")
                .and_then(|rows| rows.as_str())
                .and_then(|rows| rows.trim_start_matches('/').split('/').next())
                == Some(key)
    })
}

/// A value of the data as a surface would have written it, for a property the
/// server adds to a screen before it goes out. `null` has no TOML and is left
/// out.
pub fn toml_of(value: &serde_json::Value) -> Option<toml::Value> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(flag) => Some(toml::Value::Boolean(*flag)),
        serde_json::Value::Number(number) => number
            .as_i64()
            .map(toml::Value::Integer)
            .or_else(|| number.as_f64().map(toml::Value::Float)),
        serde_json::Value::String(text) => Some(toml::Value::String(text.clone())),
        serde_json::Value::Array(items) => Some(toml::Value::Array(
            items.iter().filter_map(toml_of).collect(),
        )),
        serde_json::Value::Object(map) => Some(toml::Value::Table(
            map.iter()
                .filter_map(|(name, value)| toml_of(value).map(|value| (name.clone(), value)))
                .collect(),
        )),
    }
}
