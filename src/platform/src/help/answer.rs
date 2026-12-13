use serde::Serialize;

use crate::error::Result;

use super::article::Article;

/// What YerlyBot answered from the articles (spec 036): its words, and the
/// articles it used; or that the articles do not answer the question, which
/// the bubble turns into an offer to write to the team.
#[derive(Debug, Clone, Serialize)]
pub struct Answer {
    pub covered: bool,
    pub text: Option<String>,
    /// The articles it named, by id and title.
    pub used: Vec<serde_json::Value>,
}

/// What the model is told it is. The articles are its only source; it names
/// those it used, and says so when they do not answer.
const INSTRUCTIONS: &str = "You are YerlyBot, the help in the corner of XL, a business and \
laboratory product. Answer the person's question only from the help articles you are given, \
in the language named, in a few plain sentences, directly and without thinking aloud. End \
the answer with the id of every article you used, each in square brackets, like \
[sales.quote], and do not write the ids or the word article anywhere else. Never name a \
screen, a button or a rule the articles do not name. If the articles do not answer the \
question, answer with exactly NOT_COVERED and nothing else.";

/// What a model that thinks before it answers wrote before its answer: a
/// model in the building may (measured on Qwen3, spec 036), and the person is
/// shown the answer alone.
pub(crate) fn without_thinking(said: &str) -> &str {
    match said.rfind("</think>") {
        Some(at) => &said[at + "</think>".len()..],
        None => said,
    }
}

/// What a model says when the articles do not answer.
const NOT_COVERED: &str = "NOT_COVERED";

/// The most articles a question is answered from.
pub const MOST_ARTICLES: usize = 3;

/// The language's name, for the model.
fn language_name(lang: &str) -> &'static str {
    match lang {
        "tr" => "Turkish",
        "de" => "German",
        _ => "English",
    }
}

/// Answer a question from the articles a search found, through the
/// workspace's model (spec 036). The model is sent the question and those
/// articles, and nothing of the workspace: no row, no name, at any level.
/// A display name in the question is rewritten to a reference first; if it
/// remains, the guard refuses the call (spec 148). None found is answered
/// without a call. Without a workspace there is no name index, and only the
/// patterns run.
pub async fn answer(
    provider: &dyn crate::agents::provider::Provider,
    handle: Option<&crate::db::Handle>,
    question: &str,
    lang: &str,
    found: &[&Article],
) -> Result<Answer> {
    answer_within(
        provider,
        handle,
        question,
        lang,
        found,
        crate::db::READ_DEADLINE,
    )
    .await
}

/// Answer a question, with the name index read deadline chosen by the caller:
/// the product passes the platform's READ_DEADLINE, and a test gives the read
/// a deadline far shorter than a large index takes, so the question is proven
/// to answer after a cut read without waiting on the machine.
pub async fn answer_within(
    provider: &dyn crate::agents::provider::Provider,
    handle: Option<&crate::db::Handle>,
    question: &str,
    lang: &str,
    found: &[&Article],
    deadline: std::time::Duration,
) -> Result<Answer> {
    let found: Vec<&Article> = found.iter().take(MOST_ARTICLES).copied().collect();
    if found.is_empty() {
        return Ok(Answer {
            covered: false,
            text: None,
            used: Vec::new(),
        });
    }
    let run = match handle {
        Some(handle) => {
            let company = crate::agents::company::available(handle).await?;
            crate::agents::guard::Run::start_within(
                handle,
                crate::agents::Level::Blind,
                company,
                chrono::Utc::now(),
                deadline,
            )
            .await?
        }
        None => crate::agents::guard::Run::blank(),
    };
    // Part C: the question is the person's words. Two records with one name
    // are not sent at all — the guard refuses the question as it was written.
    let mut references = crate::agents::turn::References::for_a_run();
    let question = match crate::agents::redact::rewrite(
        run.known_names(),
        question.trim(),
        &[],
        &mut references,
    ) {
        crate::agents::redact::Rewrite::Words(words) => words,
        crate::agents::redact::Rewrite::Choose(_) => question.trim().to_string(),
    };
    let mut words = format!(
        "Answer in: {}\nQuestion: {}\n\nArticles:\n",
        language_name(lang),
        question
    );
    for article in &found {
        words.push_str(&format!(
            "\n[{}] {}\n{}\n",
            article.id, article.title, article.text
        ));
    }
    let asked = crate::agents::provider::Asked {
        instructions: INSTRUCTIONS,
        workspace: None,
        tools: Vec::new(),
        said: vec![crate::agents::provider::Said::Person { words }],
        guard: {
            // The articles are this repository's words, not a record's. The
            // question is not exempt: a display name in it is refused.
            for article in &found {
                run.allow(&article.title);
                run.allow(&article.text);
            }
            Some(run)
        },
    };
    let started = std::time::Instant::now();
    let reply = provider.reply(&asked).await;
    let took_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let reply = match reply {
        Ok(reply) => reply,
        Err(err) => {
            tracing::warn!(took_ms, code = %err.code, "a help question went unanswered");
            return Err(err);
        }
    };
    // By its shape, never its words (spec 033).
    tracing::info!(
        took_ms,
        tokens_in = reply.tokens_in,
        tokens_out = reply.tokens_out,
        "a help question was answered"
    );
    let said = reply.words.unwrap_or_default();
    let said = without_thinking(&said).trim();
    if said.is_empty() || said.contains(NOT_COVERED) {
        return Ok(Answer {
            covered: false,
            text: None,
            used: Vec::new(),
        });
    }
    let mut text = said.to_string();
    let mut used = Vec::new();
    for article in &found {
        let named = format!("[{}]", article.id);
        if text.contains(&named) {
            text = text.replace(&named, "");
            used.push(serde_json::json!({ "id": article.id, "title": article.title }));
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.replace(" .", ".").replace(" ,", ",");
    // A model that answers with the article alone has said: read this one.
    let text = (!text
        .trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
        .is_empty())
    .then_some(text);
    Ok(Answer {
        covered: true,
        text,
        used,
    })
}
