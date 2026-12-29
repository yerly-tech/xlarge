//! YerlyBot, the bubble in the corner of every screen (spec 036): the help
//! articles a person may read, in their language, found by what they type,
//! and the ones about the screen they are on.
//!
//! Off unless the server was started with it on. The binary says so at boot
//! (`open`), and a product that never does — Yerly, whose merchants use this
//! same client at plus.yerly.app — shows no bubble, and its server answers
//! none of these actions.

use std::sync::OnceLock;

use xlarge_platform::context::Ctx;
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::help::{Article, Library};
use xlarge_platform::permission;
use xlarge_platform::registry::{ActionDef, ActionKind, Registry, SubjectDef};
use xlarge_platform::support;

use crate::product;
use crate::shell::{group_rank, may_open};

/// What the bubble offers on this server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Helper {
    /// Whether a person may write to the team: only where the console knows
    /// this server's company door (spec 036's second task).
    pub team: bool,
}

static OPEN: OnceLock<Helper> = OnceLock::new();

/// Turn the bubble on for this process. Once: a second call is ignored, so
/// every test fixture may say it.
pub fn open(helper: Helper) {
    let _ = OPEN.set(helper);
}

/// The bubble on this server, when it is on.
pub fn opened() -> Option<Helper> {
    OPEN.get().copied()
}

/// What `shell.describe` tells the client: the bubble, for somebody who
/// works here, and nothing for a customer following a link or a guest.
pub fn described(ctx: &Ctx) -> Option<serde_json::Value> {
    let helper = opened()?;
    let principal = ctx.principal();
    if principal.portal.is_some() || principal.guest.is_some() || principal.is_stranger() {
        return None;
    }
    Some(serde_json::json!({ "team": helper.team }))
}

static LIBRARY: tokio::sync::Mutex<Option<&'static Library>> = tokio::sync::Mutex::const_new(None);

/// What turns a text into a vector, where the server has a model for search
/// by meaning (spec 036, task 9). Said once, before the library is first read.
static MEANING: OnceLock<std::sync::Arc<dyn xlarge_platform::help::Embedder>> = OnceLock::new();

/// Search the articles by meaning too. Once; before anybody asks.
pub fn understand(embedder: std::sync::Arc<dyn xlarge_platform::help::Embedder>) {
    let _ = MEANING.set(embedder);
}

/// The meaning service that was down at boot has answered: give the articles
/// their vectors, and read them again if they were already read by words
/// alone. A service that comes back late is not one the person waits for.
pub async fn understand_later(
    embedder: std::sync::Arc<dyn xlarge_platform::help::Embedder>,
) -> Result<()> {
    if MEANING.set(embedder).is_err() {
        return Ok(());
    }
    let mut slot = LIBRARY.lock().await;
    if slot.is_some() {
        // The words-only library is left where it is, held by whoever is
        // reading it; a replaced library is one per recovery, not per search.
        let library: &'static Library = Box::leak(Box::new(build().await?));
        *slot = Some(library);
    }
    Ok(())
}

/// The articles read and indexed, by meaning where this server has it.
async fn build() -> Result<Library> {
    match MEANING.get() {
        Some(embedder) => {
            match Library::open_with_meaning(&product().help(), embedder.clone()).await {
                Ok(library) => Ok(library),
                // A model that was there at boot and failed while the
                // articles were read: the words still find them, and the
                // person is answered rather than shown an error.
                Err(err) => {
                    tracing::warn!(
                        code = %err.code,
                        "the help articles could not be vectorised; they are searched by their words alone"
                    );
                    Library::open(&product().help()).await
                }
            }
        }
        None => Library::open(&product().help()).await,
    }
}

/// The build's articles, read and indexed the first time anybody asks — or
/// at boot, where the server reads them before anybody does (`ready`).
async fn library() -> Result<&'static Library> {
    let mut slot = LIBRARY.lock().await;
    if let Some(library) = *slot {
        return Ok(library);
    }
    let library: &'static Library = Box::leak(Box::new(build().await?));
    *slot = Some(library);
    Ok(library)
}

/// Read and index the articles now, so the first person to search does not
/// wait for every article to be turned into vectors.
pub async fn ready() -> Result<()> {
    library().await.map(|_| ())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "help.home",
            // Everybody who works here; who may read which article is asked
            // of the screens it is about.
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The help articles about the screen a person is on, and every one by topic",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = xlarge_platform::wire::read(input)?;
                    home(&ctx, &asked).await
                })
            },
        },
        ActionDef {
            name: "help.search",
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The help articles that answer what a person typed, best first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = xlarge_platform::wire::read(input)?;
                    search(&ctx, &asked).await
                })
            },
        },
        ActionDef {
            name: "support.threads",
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A person's conversations with the team, the one moved last first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    to_the_team(&ctx)?;
                    let rows = support::mine(ctx.handle(), ctx.actor()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "support.thread",
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One of a person's conversations with the team, to read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    to_the_team(&ctx)?;
                    let asked: Asked = xlarge_platform::wire::read(input)?;
                    let thread = support::one(ctx.handle(), ctx.actor(), &asked.id).await?;
                    serde_json::to_value(thread)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "support.write",
            // Everybody who works here, on their own behalf.
            permission: "support.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write to the team: a new conversation, or more in one of yours",
            // The chain says a message was written, and to which conversation,
            // never what it said (spec 036).
            personal: &["text"],
            handler: |ctx, input| {
                Box::pin(async move {
                    to_the_team(&ctx)?;
                    let asked: Writing = xlarge_platform::wire::read(input)?;
                    let id = support::write(
                        &ctx,
                        &asked.text,
                        asked.screen.as_deref(),
                        asked.thread.as_deref(),
                    )
                    .await?;
                    Ok(serde_json::json!({ "id": id }))
                })
            },
        },
        ActionDef {
            name: "support.reply",
            // The console's, through the company door: the machine acting for
            // one of its accounts. The owner holds the permission too and is
            // refused by `support::reply`, which asks who is answering.
            permission: "support.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The team answers a conversation (the company console only)",
            personal: &["text"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Writing = xlarge_platform::wire::read(input)?;
                    let thread = asked.thread.unwrap_or_default();
                    support::reply(&ctx, &thread, &asked.text).await?;
                    Ok(serde_json::json!({ "id": thread, "state": "answered" }))
                })
            },
        },
        ActionDef {
            name: "help.ask",
            // Everybody who works here, where the workspace has a model: the
            // model is sent the question and the articles found for it,
            // never a row (spec 036).
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Answer a question from the help articles, with the workspace's model",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = xlarge_platform::wire::read(input)?;
                    ask(&ctx, &asked).await
                })
            },
        },
        ActionDef {
            name: "help.article",
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One help article, to read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = xlarge_platform::wire::read(input)?;
                    article(&ctx, &asked).await
                })
            },
        },
    ]
}

/// What each write to the team is about, for the chain: the conversation.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "support.write",
        kind: "support_thread",
        id: "id",
    },
    SubjectDef {
        action: "support.reply",
        kind: "support_thread",
        id: "id",
    },
];

/// A message to the team, or the team's answer.
#[derive(serde::Deserialize)]
struct Writing {
    #[serde(default)]
    text: String,
    screen: Option<String>,
    /// The conversation it goes on; none starts one.
    thread: Option<String>,
}

/// Writing to the team is offered on this server, to somebody who works here.
fn to_the_team(ctx: &Ctx) -> Result<()> {
    let_in(ctx)?;
    if !opened().is_some_and(|helper| helper.team) {
        return Err(AppError::not_found("helper.no_team"));
    }
    Ok(())
}

/// What the bubble asks with.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Asked {
    /// The person's language; the fallback's when it is not one the product
    /// speaks.
    lang: String,
    /// The screen on display (`partners.list`), for `help.home`.
    screen: Option<String>,
    query: String,
    id: String,
}

/// The bubble is on, and this is somebody who works here.
fn let_in(ctx: &Ctx) -> Result<()> {
    if described(ctx).is_none() {
        return Err(AppError::not_found("helper.closed"));
    }
    Ok(())
}

/// Whether this person may read an article: their workspace has its module,
/// and they may use one of the screens it is about. One about no screen is
/// for everybody.
fn may_read(ctx: &Ctx, registry: &Registry, article: &Article) -> bool {
    let has_module =
        entitlement::is_platform(&article.module) || ctx.entitled().contains(&article.module);
    has_module
        && (article.screens.is_empty()
            || article
                .screens
                .iter()
                .any(|screen| may_use(ctx, registry, screen)))
}

/// Whether this person may use a screen: open it, when it reads rows, and
/// send one of its forms, when it only holds forms. `may_open` lets anybody
/// open a screen that reads nothing — what its form sends is refused on its
/// own — but an article about inviting people is no article for somebody
/// who may not invite.
fn may_use(ctx: &Ctx, registry: &Registry, screen: &str) -> bool {
    if !may_open(ctx, registry, screen) {
        return false;
    }
    let Some(def) = product()
        .surface(screen)
        .ok()
        .and_then(|text| xlarge_catalog::SurfaceDef::parse(text).ok())
    else {
        return false;
    };
    if def.query.is_some() {
        return true;
    }
    let mut submits = def
        .components
        .iter()
        .filter_map(|component| component.properties.get("submit"))
        .filter_map(|submit| submit.as_str())
        .peekable();
    submits.peek().is_none() || submits.any(|action| registry.authorize(ctx, action).is_ok())
}

/// An article as a list shows it.
fn summary(article: &Article) -> serde_json::Value {
    serde_json::json!({
        "id": article.id,
        "title": article.title,
        "module": article.module,
    })
}

/// The menu group a screen is in: the platform's own list, then the
/// modules' manifests. An article is filed under its first screen's group.
fn group_of(article: &Article) -> String {
    let product = product();
    for screen in &article.screens {
        if let Some(found) = product
            .platform_nav()
            .iter()
            .find(|(surface, ..)| surface == screen)
        {
            return found.2.to_string();
        }
        if let Ok(manifests) = product.manifests() {
            for manifest in manifests {
                if let Some(entry) = manifest.extends.nav.iter().find(|e| &e.surface == screen) {
                    return entry.group.clone();
                }
            }
        }
    }
    // A screen of a module that is not in the menu: the module's own group.
    if let Ok(manifests) = product.manifests()
        && let Some(entry) = manifests
            .iter()
            .find(|manifest| manifest.key == article.module)
            .and_then(|manifest| manifest.extends.nav.first())
    {
        return entry.group.clone();
    }
    "system".to_string()
}

/// How many articles about this screen the home tab offers.
const FOR_A_SCREEN: usize = 5;

/// How many a search answers with.
const FOUND: usize = 8;

async fn home(ctx: &Ctx, asked: &Asked) -> Result<serde_json::Value> {
    let_in(ctx)?;
    let library = library().await?;
    let registry = crate::registry()?;
    let readable: Vec<&Article> = library
        .all(&asked.lang)
        .into_iter()
        .filter(|article| may_read(ctx, &registry, article))
        .collect();

    // About this screen; failing that, about its module.
    let mut here: Vec<serde_json::Value> = Vec::new();
    if let Some(screen) = asked.screen.as_deref() {
        let about_it = readable
            .iter()
            .filter(|article| article.screens.iter().any(|s| s == screen));
        here.extend(about_it.take(FOR_A_SCREEN).map(|a| summary(a)));
        if here.is_empty() {
            let module = screen.split('.').next().unwrap_or_default();
            here.extend(
                readable
                    .iter()
                    .filter(|article| article.module == module)
                    .take(FOR_A_SCREEN)
                    .map(|a| summary(a)),
            );
        }
    }

    // Every one, by the menu's groups in the menu's order.
    let mut groups: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
    for article in &readable {
        let group = group_of(article);
        match groups.iter_mut().find(|(known, _)| *known == group) {
            Some((_, articles)) => articles.push(summary(article)),
            None => groups.push((group, vec![summary(article)])),
        }
    }
    groups.sort_by_key(|(group, _)| (group_rank(group), group.clone()));
    let topics: Vec<serde_json::Value> = groups
        .into_iter()
        .map(|(group, articles)| serde_json::json!({ "group": group, "articles": articles }))
        .collect();

    // Whether YerlyBot can answer in words here: the workspace has a model of
    // its own, or this server provides the company's (spec 148). The mode the
    // switch reads, and the ready questions an empty bubble offers, follow
    // from that answer and from the kind of business the demo was made as.
    let status = xlarge_platform::agents::status(ctx.handle()).await?;
    let drafts = if status.answers {
        let kind = xlarge_platform::agents::drafts::demo_kind(ctx.handle())
            .await
            .unwrap_or_else(|| "general".to_string());
        let screen = asked.screen.as_deref().unwrap_or_default();
        xlarge_platform::agents::drafts::for_screen(&kind, screen, &asked.lang)?
    } else {
        Vec::new()
    };
    Ok(serde_json::json!({
        "forScreen": here,
        "topics": topics,
        "ask": status.answers,
        "level": status.level,
        "company": status.company,
        "drafts": drafts,
        // Which lending a question uses. The bubble reads these; it does not
        // name a module of its own.
        "readingRights": xlarge_platform::connector::READING,
        "quoteRights": xlarge_platform::agents::drafts::quote_rights(),
        "quoteWords": xlarge_platform::agents::drafts::quote_words(),
    }))
}

async fn search(ctx: &Ctx, asked: &Asked) -> Result<serde_json::Value> {
    let_in(ctx)?;
    let library = library().await?;
    let registry = crate::registry()?;
    let rows: Vec<serde_json::Value> = library
        .search(&asked.query, &asked.lang)
        .await?
        .into_iter()
        .filter(|article| may_read(ctx, &registry, article))
        .take(FOUND)
        .map(summary)
        .collect();
    Ok(serde_json::json!({ "rows": rows }))
}

/// The longest question taken.
const LONGEST_QUESTION: usize = 500;

/// A question in words, answered from the articles this person may read.
async fn ask(ctx: &Ctx, asked: &Asked) -> Result<serde_json::Value> {
    let_in(ctx)?;
    let question = asked.query.trim();
    if question.is_empty() {
        return Err(AppError::new("help.no_question").on_field("query"));
    }
    if question.chars().count() > LONGEST_QUESTION {
        return Err(AppError::new("help.too_long")
            .with("most", LONGEST_QUESTION)
            .on_field("query"));
    }
    if xlarge_platform::agents::company::available(ctx.handle()).await? {
        xlarge_platform::agents::company::admit(ctx.handle(), ctx.actor()).await?;
    }
    let provider =
        xlarge_platform::agents::provider_for_person(ctx.handle(), Some(ctx.actor())).await?;
    let library = library().await?;
    let registry = crate::registry()?;
    let found: Vec<&Article> = library
        .search(question, &asked.lang)
        .await?
        .into_iter()
        .filter(|article| may_read(ctx, &registry, article))
        .take(xlarge_platform::help::MOST_ARTICLES)
        .collect();
    let answer = xlarge_platform::help::answer(
        provider.as_ref(),
        Some(ctx.handle()),
        question,
        &asked.lang,
        &found,
    )
    .await?;
    serde_json::to_value(answer).map_err(|_| AppError::internal("action.bad_output"))
}

async fn article(ctx: &Ctx, asked: &Asked) -> Result<serde_json::Value> {
    let_in(ctx)?;
    let library = library().await?;
    let registry = crate::registry()?;
    // One this person may not read is answered as one that does not exist.
    let found = library
        .article(&asked.id, &asked.lang)
        .filter(|article| may_read(ctx, &registry, article))
        .ok_or_else(|| AppError::not_found("help.not_found"))?;
    serde_json::to_value(found).map_err(|err| {
        tracing::error!(error = %err, "a help article could not be serialised");
        AppError::internal("action.bad_output")
    })
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["support.reply"],
    };
