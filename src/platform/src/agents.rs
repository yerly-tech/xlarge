//! The model a workspace's agent talks to (spec 033, ADR 0007, 0013, 0015).
//!
//! Nothing calls a model until a workspace's owner registers one, and the
//! product is complete without. A model is either **local** — one the server's
//! operator made reachable, named in the server's settings, never typed as an
//! address on a screen — or **cloud**, a provider at an `https` address with
//! the workspace's own key (BYOK). Which it is follows from where it runs.
//!
//! The key is sealed under the server's sealing key (`second_step::Key`, from
//! the server's secrets, never from the database) and kept in a table of its
//! own that no takeout carries (`door::KEPT_OUT`), so a copy of the database
//! opens nothing, a backup holds nothing, and a workspace restored on another
//! server asks its owner for the key again. Nothing answers a client with it.
//!
//! On the hosted service, cloud providers stay closed until what XL's privacy
//! page and data processing agreement say about them is published (Yerly Tech,
//! 2026-10-05): a server setting, closed there and open on
//! a self-hosted Community server, whose business is its own data controller.

pub mod company;
pub mod drafts;
pub mod guard;
pub mod guide;
pub mod load;
pub mod memory;
pub mod open;
pub mod prompt;
pub mod provider;
pub mod redact;
pub mod rig;
pub mod turn;
pub mod untrusted;
pub mod walk;

use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Utc};
pub use company::CompanyModel;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind};
use crate::second_step::Key;

/// How a provider is spoken to: an OpenAI-compatible endpoint (a local Ollama
/// or vLLM, and most cloud providers) or Anthropic's own API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Openai,
    Anthropic,
}

impl Shape {
    pub fn as_str(self) -> &'static str {
        match self {
            Shape::Openai => "openai",
            Shape::Anthropic => "anthropic",
        }
    }

    fn parse(text: &str) -> Result<Self> {
        match text {
            "openai" => Ok(Shape::Openai),
            "anthropic" => Ok(Shape::Anthropic),
            other => Err(AppError::new("agents.unknown_shape")
                .with("shape", other)
                .on_field("shape")),
        }
    }

    /// Where a cloud provider of this shape answers, when the owner names none.
    fn default_endpoint(self) -> &'static str {
        match self {
            Shape::Openai => "https://api.openai.com/v1",
            Shape::Anthropic => "https://api.anthropic.com",
        }
    }
}

/// A model the server's operator made reachable: a name a workspace's owner
/// picks, and an address nobody types on a screen. A private address chosen
/// from a screen is how a server is made to call itself (`egress.rs`), so it
/// is the operator's to give.
#[derive(Debug, Clone)]
pub struct LocalModel {
    pub name: String,
    pub base_url: String,
    pub shape: Shape,
}

/// What this server allows, set once at boot.
#[derive(Debug, Default)]
pub struct Settings {
    /// The key provider keys are sealed with. Without one, no cloud provider's
    /// key can be kept, and none is registered.
    pub sealing: Option<Arc<Key>>,
    /// Whether a cloud provider may be registered here. Closed on the hosted
    /// service until its legal pages say what happens then.
    pub cloud_closed: bool,
    pub local: Vec<LocalModel>,
    /// The model this server provides to every workspace that has none of its
    /// own, at blind only (spec 148). Its key lives here, never in a database.
    pub company: Option<CompanyModel>,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// Say what this server allows. Once: a second call is ignored, so that every
/// test fixture may say it.
pub fn configure(settings: Settings) {
    let _ = SETTINGS.set(settings);
}

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_init(Settings::default)
}

/// How much a model is shown (ADR 0007): only the person's words and the
/// tools (the default), tools' answers with what is sensitive masked, or
/// tools' answers whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Blind,
    Masked,
    Full,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Blind => "blind",
            Level::Masked => "masked",
            Level::Full => "full",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "blind" => Ok(Level::Blind),
            "masked" => Ok(Level::Masked),
            "full" => Ok(Level::Full),
            other => Err(AppError::new("agents.unknown_level")
                .with("level", other)
                .on_field("level")),
        }
    }
}

/// The owner's word that a cloud model may be shown the workspace's records
/// whole: who, when, and which wording they agreed to.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Consent {
    pub by: String,
    pub at: DateTime<Utc>,
    pub wording: String,
}

/// The wording an owner agrees to for *full* on a cloud model, by its version:
/// the words are the client's dictionary's (`agents.consent.text.v1`), and the
/// chain keeps which version was agreed to.
pub const CONSENT_WORDING: &str = "agents.consent.text.v1";

/// The model, as a screen is shown it: never the key, only whether there is
/// one this server can open.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub place: String,
    pub shape: String,
    pub endpoint: String,
    pub model: String,
    pub level: String,
    pub consent: Option<Consent>,
    pub version: i64,
}

/// What `agents.model` answers: the model if there is one, and what this
/// server allows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub model: Option<Model>,
    /// A key is kept for this workspace, and this server can open it.
    pub key_set: bool,
    pub key_set_at: Option<DateTime<Utc>>,
    pub cloud_closed: bool,
    pub can_keep_a_key: bool,
    pub local: Vec<String>,
}

const MODEL_FIELDS: &str = "place, shape, endpoint, model, level, consent, version";

/// The workspace's model, if one is registered.
pub async fn model(handle: &Handle) -> Result<Option<Model>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {MODEL_FIELDS} FROM type::record('agent_model', 'the')"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The model a workspace's assistant is answered by: its own when it has one,
/// otherwise the company's, at blind only (spec 148). A workspace with its own
/// keeps it and its own level.
pub async fn effective_model(handle: &Handle) -> Result<Option<Model>> {
    if let Some(model) = model(handle).await? {
        return Ok(Some(model));
    }
    let Some(company) = company::enabled() else {
        return Ok(None);
    };
    Ok(Some(Model {
        place: "cloud".into(),
        shape: Shape::Openai.as_str().into(),
        endpoint: company.url.clone(),
        model: company.models.first().cloned().unwrap_or_default(),
        level: Level::Blind.as_str().into(),
        consent: None,
        version: 0,
    }))
}

/// Whether the assistant can answer here: a model of the workspace's own, or
/// the company's.
pub async fn has_model(handle: &Handle) -> Result<bool> {
    Ok(effective_model(handle).await?.is_some())
}

/// What the bubble's status call tells the client about the mode (spec 148,
/// part B): the level the person actually runs at, whether the company's
/// model is the one answering, and whether any model answers at all. The
/// switch reads this; it never sends a level back, so it can never ask for
/// more than the workspace was given, and never above blind on the company's.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub level: String,
    pub company: bool,
    pub answers: bool,
}

pub async fn status(handle: &Handle) -> Result<Status> {
    let model = effective_model(handle).await?;
    let level = model.as_ref().map(turn::level_of).unwrap_or(Level::Blind);
    Ok(Status {
        level: level.as_str().to_string(),
        company: company::available(handle).await?,
        answers: model.is_some(),
    })
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct KeptKey {
    sealed: String,
    key_id: String,
    set_at: DateTime<Utc>,
}

/// The key stays in its private table, but both records must come from
/// the same transaction so a concurrent save cannot mix providers.
async fn model_and_key(handle: &Handle) -> Result<(Option<Model>, Option<KeptKey>)> {
    let mut found = handle
        .guarded(format!(
            "SELECT {MODEL_FIELDS} FROM type::record('agent_model', 'the');
             SELECT sealed, key_id, set_at FROM type::record('agent_key', 'the');"
        ))
        .run()
        .await?;
    Ok((found.take(0)?, found.take(1)?))
}

/// The provider key, opened, for the one call that needs it. `None` when there
/// is none, or when it was sealed by another server's key (a restore): the
/// owner enters it again.
pub async fn provider_key(handle: &Handle) -> Result<Option<String>> {
    open_key(model_and_key(handle).await?.1)
}

fn open_key(kept: Option<KeptKey>) -> Result<Option<String>> {
    let (Some(kept), Some(sealing)) = (kept, settings().sealing.as_ref()) else {
        return Ok(None);
    };
    if kept.key_id != sealing.id() {
        return Ok(None);
    }
    let opened = sealing.open(&kept.sealed)?;
    String::from_utf8(opened)
        .map(Some)
        .map_err(|_| AppError::internal("agents.key_unreadable"))
}

/// The workspace's model, ready to be asked (spec 033): on the
/// wire its place allows — a local model only at the address the operator
/// named, a cloud provider only through the egress rule, at the address the
/// owner chose, with the workspace's key. A server with cloud providers closed
/// calls none, whatever is registered.
pub async fn provider_for(handle: &Handle) -> Result<Box<dyn provider::Provider>> {
    provider_for_person(handle, None).await
}

/// `provider_for`, and whose ask it is when the company's model answers: its
/// counts go to that person, by a digest.
pub async fn provider_for_person(
    handle: &Handle,
    person: Option<&str>,
) -> Result<Box<dyn provider::Provider>> {
    let (model, kept) = model_and_key(handle).await?;
    let Some(model) = model else {
        let Some(company) = company::enabled() else {
            return Err(AppError::new("agents.no_model"));
        };
        return Ok(Box::new(company::CompanyProvider::from_settings(
            handle,
            handle.database(),
            person,
            company,
        )));
    };
    let settings = settings();
    let egress = crate::egress::current();
    match model.place.as_str() {
        "local" => {
            let local = settings
                .local
                .iter()
                .find(|local| local.name == model.endpoint)
                .ok_or_else(|| {
                    AppError::new("agents.no_such_local_model").with("name", &model.endpoint)
                })?;
            Ok(Box::new(rig::RigProvider::new(
                local.shape,
                rig::Wire::inside(egress, &local.base_url),
                &local.base_url,
                None,
                &model.model,
            )))
        }
        "cloud" => {
            if settings.cloud_closed {
                return Err(AppError::forbidden("agents.cloud_closed"));
            }
            let shape = Shape::parse(&model.shape)?;
            let key = open_key(kept)?.ok_or_else(|| AppError::new("agents.needs_a_key"))?;
            Ok(Box::new(rig::RigProvider::new(
                shape,
                rig::Wire::cloud(egress),
                &model.endpoint,
                Some(key),
                &model.model,
            )))
        }
        other => Err(AppError::new("agents.unknown_place").with("place", other)),
    }
}

/// A request in words, as a screen sends it (spec 033): the words, the set
/// of rights the person lent for it, and the conversation it continues, if it
/// continues one (spec 095; a conversation's own screen sends its id).
#[derive(Debug, Deserialize)]
pub struct Asking {
    #[serde(default)]
    pub words: String,
    #[serde(default)]
    pub rights: String,
    pub resume: Option<memory::Resume>,
    #[serde(default, alias = "id")]
    pub conversation: Option<String>,
    /// The language the person reads the product in (the client sends `lang`),
    /// which chooses the product prompt (spec 148, part G).
    #[serde(default)]
    pub lang: Option<String>,
    /// One record the person chose on a card, when a name had several matches
    /// (spec 148, part C). Its id came back with the card.
    #[serde(default)]
    pub choice: Option<String>,
    /// The same, when several choices were made one after another.
    #[serde(default)]
    pub choices: Vec<String>,
    /// How many panels are open on this person's screen (spec 150, part C).
    /// Absent is none. Three already open refuses another `screen.open` of
    /// screens; a guide is still allowed and closes them.
    #[serde(default)]
    pub panels: Option<u32>,
}

impl Asking {
    fn chosen(&self) -> Vec<String> {
        let mut chosen = self.choices.clone();
        if let Some(choice) = &self.choice
            && !chosen.contains(choice)
        {
            chosen.push(choice.clone());
        }
        chosen
    }
}

/// The most of a person's words one request carries.
pub const MOST_WORDS: usize = 2000;

/// Where rig writes what was sent to a model and what came back, pretty-printed,
/// at TRACE (measured on rig 0.45.0, `providers::internal::trace_json`). A
/// server turns these off whatever its log level, so no log line ever holds
/// the words of either side. The SDK traces bodies even before Wire checks them.
pub const NEVER_LOGGED: [&str; 3] = ["rig::completions", "rig::streaming", "anthropic"];

/// The door's name for a request in words. Not an action of the registry: it
/// is answered where the registry is, because every step of it is a call to
/// the registry, and it is never a tool an agent may call.
pub const ASK: &str = "agents.ask";

/// Carry out a request in words with the workspace's model, under the
/// person's lending: what the door calls for `agents.ask`.
pub async fn ask_in_words(
    registry: &crate::registry::Registry,
    ctx: &crate::context::Ctx,
    input: serde_json::Value,
) -> Result<turn::Answered> {
    let asking: Asking = read(input)?;
    // The client says how many panels are showing. A test that calls the
    // turn directly leaves the count at whatever it noted, or zero.
    open::note_panels(ctx.actor(), asking.panels.unwrap_or(0));
    let words = asking.words.trim();
    if asking.resume.is_none() && words.is_empty() {
        return Err(AppError::new("agents.no_words").on_field("words"));
    }
    if words.chars().count() > MOST_WORDS {
        return Err(AppError::new("agents.too_many_words")
            .with("most", MOST_WORDS)
            .on_field("words"));
    }
    // The company's model is counted before it is called; a workspace with its
    // own model is not on the company's limits.
    if company::available(ctx.handle()).await? {
        company::admit(ctx.handle(), ctx.actor()).await?;
    }
    let provider = provider_for_person(ctx.handle(), Some(ctx.actor())).await?;
    if let Some(resume) = &asking.resume {
        return memory::resume(registry, ctx, provider.as_ref(), resume).await;
    }
    memory::converse_choosing(
        registry,
        ctx,
        provider.as_ref(),
        words,
        &asking.rights,
        asking.conversation.as_deref(),
        &asking.chosen(),
        asking.lang.as_deref(),
    )
    .await
}

/// Write a first version of one field with the workspace's model (spec 095):
/// what the door calls for `agents.draft`.
pub async fn draft_in_words(
    registry: &crate::registry::Registry,
    ctx: &crate::context::Ctx,
    input: serde_json::Value,
) -> Result<memory::Drafted> {
    let asked: memory::Drafting = read(input)?;
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("agent.person_only"));
    }
    if company::available(ctx.handle()).await? {
        company::admit(ctx.handle(), ctx.actor()).await?;
    }
    let provider = provider_for_person(ctx.handle(), Some(ctx.actor())).await?;
    memory::draft(registry, ctx, provider.as_ref(), asked).await
}

/// The pictures a model may be sent (spec 113), by their type.
pub const PICTURES: [&str; 4] = ["image/jpeg", "image/png", "image/webp", "image/gif"];

/// The largest picture a model is sent: five megabytes, what Anthropic's API
/// takes of one image.
pub const MOST_PICTURE_BYTES: usize = 5 * 1024 * 1024;

/// Only `look_at` constructs a picture, after checking its type and decoded
/// size. A direct `Provider::reply` caller cannot supply unchecked base64.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Picture {
    media_type: String,
    bytes: usize,
    #[serde(skip)]
    base64: String,
}

/// What a picture says, read by the workspace's model (spec 113: a receipt):
/// the words it answers `ask` with, after `instructions`. Its bytes go to the
/// model and nowhere else; the log line has the call's shape, never what was
/// sent or answered.
pub async fn look_at(
    provider: &dyn provider::Provider,
    instructions: &'static str,
    ask: &str,
    media_type: &str,
    bytes: &[u8],
) -> Result<String> {
    if !PICTURES.contains(&media_type) {
        return Err(AppError::new("agents.not_a_picture").with("type", media_type));
    }
    if bytes.len() > MOST_PICTURE_BYTES {
        return Err(AppError::new("agents.picture_too_large")
            .with("most", MOST_PICTURE_BYTES / (1024 * 1024)));
    }
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    // A picture is the person's own bytes, not a record's value: the guard
    // still reads the words beside it for patterns, and exempts the picture's
    // own text, where a random run of digits is not a phone number. This is
    // reached only for the workspace's own model. `expense.read_receipt`
    // refuses before encoding when that model is absent, so the company's
    // model is never given the picture (spec 148).
    let run = guard::Run::blank();
    run.allow(&encoded);
    let sent = provider::Asked {
        instructions,
        workspace: None,
        tools: Vec::new(),
        said: vec![provider::Said::Looking {
            words: ask.to_string(),
            picture: Picture {
                media_type: media_type.to_string(),
                bytes: bytes.len(),
                base64: encoded,
            },
        }],
        guard: Some(run),
    };
    let started = std::time::Instant::now();
    let reply = provider.reply(&sent).await;
    let took_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let reply = match reply {
        Ok(reply) => reply,
        Err(err) => {
            tracing::warn!(took_ms, code = %err.code, "a picture went unread");
            return Err(err);
        }
    };
    tracing::info!(
        took_ms,
        tokens_in = reply.tokens_in,
        tokens_out = reply.tokens_out,
        "a picture was read"
    );
    Ok(
        crate::help::without_thinking(&reply.words.unwrap_or_default())
            .trim()
            .to_string(),
    )
}

pub async fn shown(handle: &Handle) -> Result<Shown> {
    let (model, kept) = model_and_key(handle).await?;
    let settings = settings();
    let opens = |kept: &KeptKey| {
        settings
            .sealing
            .as_ref()
            .is_some_and(|sealing| sealing.id() == kept.key_id)
    };
    Ok(Shown {
        key_set: kept.as_ref().is_some_and(opens),
        key_set_at: kept
            .as_ref()
            .filter(|kept| opens(kept))
            .map(|kept| kept.set_at),
        model,
        cloud_closed: settings.cloud_closed,
        can_keep_a_key: settings.sealing.is_some(),
        local: settings.local.iter().map(|m| m.name.clone()).collect(),
    })
}

/// What an owner sends to register a model, or to change it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registering {
    place: String,
    #[serde(default)]
    shape: Option<String>,
    #[serde(default)]
    endpoint: Option<String>,
    model: String,
    /// A cloud provider's key. Named so the registry's redaction hides it from
    /// every hook and from the chain (`registry::SECRETS`).
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    version: Option<i64>,
}

/// Register the workspace's model, or change it. Answers the model as a
/// screen is shown it.
async fn register(handle: &Handle, asked: Registering) -> Result<Shown> {
    let settings = settings();
    let model_name = asked.model.trim().to_string();
    if model_name.is_empty() || model_name.len() > 120 {
        return Err(AppError::new("agents.no_model_name").on_field("model"));
    }
    let (place, shape, endpoint) = match asked.place.as_str() {
        "local" => {
            let name = asked.endpoint.as_deref().map(str::trim).unwrap_or_default();
            let local = settings
                .local
                .iter()
                .find(|local| local.name == name)
                .ok_or_else(|| {
                    AppError::new("agents.no_such_local_model")
                        .with("name", name)
                        .on_field("endpoint")
                })?;
            ("local", local.shape, local.name.clone())
        }
        "cloud" => {
            if settings.cloud_closed {
                return Err(AppError::forbidden("agents.cloud_closed"));
            }
            let shape = Shape::parse(asked.shape.as_deref().unwrap_or_default())?;
            let endpoint = asked
                .endpoint
                .as_deref()
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .unwrap_or(shape.default_endpoint())
                .trim_end_matches('/')
                .to_string();
            crate::egress::check_https(&endpoint).map_err(|err| err.on_field("endpoint"))?;
            ("cloud", shape, endpoint)
        }
        other => {
            return Err(AppError::new("agents.unknown_place")
                .with("place", other)
                .on_field("place"));
        }
    };

    // Seal a replacement before changing either record.
    let sealed = match (place, asked.api_key.as_deref().map(str::trim)) {
        ("cloud", Some(key)) if !key.is_empty() => {
            if key.len() < 8 || key.len() > 500 || key.chars().any(char::is_whitespace) {
                return Err(AppError::new("agents.bad_key").on_field("apiKey"));
            }
            let sealing = settings
                .sealing
                .as_ref()
                .ok_or_else(|| AppError::new("agents.no_sealing_key"))?;
            Some(sealing.seal(key.as_bytes())?)
        }
        _ => None,
    };

    // Only the same endpoint keeps the key and consent. An owner can move
    // to another cloud endpoint and enter its key later.
    let version = asked.version;
    handle
        .guarded(
            "LET $was = type::record('agent_model', 'the').*;
             IF $was != NONE AND $version != $was.version {
                 THROW '{\"code\":\"agents.stale\",\"field\":\"version\"}'
             };
             LET $same = $was.place = $place AND $was.endpoint = $endpoint;
             IF $place = 'cloud' AND !$sealed AND (
                 $was.place != 'cloud' OR
                 ($same AND (!$key_id OR type::record('agent_key', 'the').key_id != $key_id))
             ) {
                 THROW '{\"code\":\"agents.needs_a_key\",\"field\":\"apiKey\"}'
             };
             UPSERT type::record('agent_model', 'the') SET
                 place = $place, shape = $shape, endpoint = $endpoint, model = $model,
                 level = IF $same THEN level ?? 'blind' ELSE 'blind' END,
                 consent = IF $same THEN consent ELSE NONE END,
                 version = ($was.version ?? 0) + 1;
             IF $sealed {
                 UPSERT type::record('agent_key', 'the') SET
                     sealed = $sealed, key_id = $key_id, set_at = time::now()
             } ELSE IF !$same OR $place != 'cloud' {
                 DELETE type::record('agent_key', 'the')
             };",
        )
        .bind("version", version)
        .bind("place", place)
        .bind("shape", shape.as_str())
        .bind("endpoint", &endpoint)
        .bind("model", &model_name)
        .bind("sealed", sealed)
        .bind("key_id", settings.sealing.as_ref().map(|key| key.id()))
        .run()
        .await?;
    shown(handle).await
}

/// Take the model away, and its key with it. Nothing calls a model after.
async fn remove(handle: &Handle) -> Result<Shown> {
    handle
        .guarded(
            "DELETE type::record('agent_model', 'the');
             DELETE type::record('agent_key', 'the');",
        )
        .run()
        .await?;
    shown(handle).await
}

#[derive(Debug, Deserialize)]
struct Leveling {
    level: String,
    version: i64,
}

/// How much the model is shown. *Full* on a cloud model needs the owner's
/// consent first; the database refuses it otherwise too.
async fn set_level(handle: &Handle, asked: Leveling) -> Result<Shown> {
    let level = Level::parse(&asked.level)?;
    let current = model(handle)
        .await?
        .ok_or_else(|| AppError::new("agents.no_model"))?;
    if level == Level::Full && current.place == "cloud" && current.consent.is_none() {
        return Err(AppError::new("agents.needs_consent").on_field("level"));
    }
    write_model(
        handle,
        asked.version,
        "level = $level",
        serde_json::json!({ "level": level.as_str() }),
    )
    .await?;
    shown(handle).await
}

#[derive(Debug, Deserialize)]
struct Versioned {
    version: i64,
}

/// The owner's word for *full* on a cloud model, kept with who, when and the
/// wording's version.
async fn consent(handle: &Handle, by: &str, asked: Versioned) -> Result<Shown> {
    write_model(
        handle,
        asked.version,
        "consent = { by: $by, at: time::now(), wording: $wording }",
        serde_json::json!({ "by": by, "wording": CONSENT_WORDING }),
    )
    .await?;
    shown(handle).await
}

/// The consent taken back: a model at *full* on a cloud falls back to blind.
async fn withdraw(handle: &Handle, asked: Versioned) -> Result<Shown> {
    write_model(
        handle,
        asked.version,
        "consent = NONE, level = IF place = 'cloud' AND level = 'full' THEN 'blind' ELSE level END",
        serde_json::json!({}),
    )
    .await?;
    shown(handle).await
}

/// One change to the model at the version the screen read.
async fn write_model(
    handle: &Handle,
    version: i64,
    set: &'static str,
    binds: serde_json::Value,
) -> Result<()> {
    let body = format!(
        "LET $was = type::record('agent_model', 'the').*;
         IF $was = NONE {{ THROW '{{\"code\":\"agents.no_model\"}}' }};
         IF $version != $was.version {{
             THROW '{{\"code\":\"agents.stale\",\"field\":\"version\"}}'
         }};
         UPDATE type::record('agent_model', 'the') SET {set}, version = $was.version + 1;"
    );
    let mut guarded = handle.guarded(body).bind("version", version);
    if let serde_json::Value::Object(fields) = binds {
        for (name, value) in fields {
            guarded = guarded.bind(name, value);
        }
    }
    guarded.run().await?;
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(input: serde_json::Value) -> Result<T> {
    serde_json::from_value(input).map_err(|err| {
        tracing::debug!(error = %err, "an agents call was not shaped as expected");
        AppError::new("action.bad_input")
    })
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The owner's: which model the workspace's agent talks to, and how much it is
/// shown; and everybody's own conversations with it (`memory`).
pub fn definitions() -> Vec<ActionDef> {
    let mut defined = models();
    defined.extend(memory::definitions());
    defined
}

fn models() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "agents.model",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The model this workspace's agent talks to, and how much it is shown; never its key",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&shown(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "agents.local",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The models in the building this server's operator named, by name",
            personal: &[],
            handler: |_ctx, _input| {
                Box::pin(async move {
                    let named: Vec<serde_json::Value> = settings()
                        .local
                        .iter()
                        .map(|local| {
                            serde_json::json!({ "name": local.name, "shape": local.shape.as_str() })
                        })
                        .collect();
                    out(&named)
                })
            },
        },
        ActionDef {
            name: "agents.set_model",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Register the model this workspace's agent talks to: a local one the server allows, or a cloud provider with the workspace's own key",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if let Some(before) = model(ctx.handle()).await? {
                        ctx.remember(&before);
                    }
                    out(&register(ctx.handle(), read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "agents.remove_model",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take the workspace's model away, and its key with it",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    if let Some(before) = model(ctx.handle()).await? {
                        ctx.remember(&before);
                    }
                    out(&remove(ctx.handle()).await?)
                })
            },
        },
        ActionDef {
            name: "agents.set_level",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "How much the model is shown: only the person's words, tools' answers masked, or whole",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if let Some(before) = model(ctx.handle()).await? {
                        ctx.remember(&before);
                    }
                    out(&set_level(ctx.handle(), read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "agents.consent",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "The owner's consent that a cloud model may be shown the workspace's records whole",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if let Some(before) = model(ctx.handle()).await? {
                        ctx.remember(&before);
                    }
                    out(&consent(ctx.handle(), ctx.actor(), read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "agents.withdraw_consent",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take the consent back; a cloud model at full falls back to blind",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if let Some(before) = model(ctx.handle()).await? {
                        ctx.remember(&before);
                    }
                    out(&withdraw(ctx.handle(), read(input)?).await?)
                })
            },
        },
    ]
}
