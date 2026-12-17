use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// One article, in one language.
#[derive(Debug, Clone, Serialize)]
pub struct Article {
    pub id: String,
    pub lang: String,
    pub module: String,
    pub title: String,
    /// The screens it is about, by name (`partners.list`): the bubble offers
    /// it on them, and a person who may open none of them is not shown it.
    pub screens: Vec<String>,
    pub blocks: Vec<Block>,
    /// Questions a person would ask that this article answers, in their own
    /// words (spec 036, task 9): searched as the article is, and by meaning.
    /// Not shown.
    #[serde(skip)]
    pub asks: Vec<String>,
    /// The words of the blocks, for the index.
    #[serde(skip)]
    pub(super) text: String,
}

/// A piece of an article, as a client draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    Heading {
        text: String,
    },
    Paragraph {
        spans: Vec<Span>,
    },
    /// Numbered: things done in this order.
    Steps {
        items: Vec<Vec<Span>>,
    },
    /// Not numbered.
    Points {
        items: Vec<Vec<Span>>,
    },
}

/// Words, bold or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub strong: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    id: String,
    module: String,
    lang: String,
    title: String,
    #[serde(default)]
    screens: Vec<String>,
    #[serde(default)]
    asks: Vec<String>,
}

/// Read one article. A file that does not start with its front matter, names
/// a language the product does not speak, or has an empty title is refused:
/// the build's own test reads every one, so this is met while writing it.
pub fn parse(source: &str) -> Result<Article> {
    let bad = |why: &str| AppError::internal("help.bad_article").with("because", why);
    let rest = source
        .strip_prefix("+++\n")
        .ok_or_else(|| bad("it does not start with +++"))?;
    let (front, body) = rest
        .split_once("\n+++\n")
        .ok_or_else(|| bad("its front matter does not end with +++"))?;
    let front: Front = toml::from_str(front).map_err(|err| bad(&err.to_string()))?;
    if !crate::i18n::LANGUAGES.contains(&front.lang.as_str()) {
        return Err(bad("it names a language the product does not speak"));
    }
    if front.title.trim().is_empty() || front.id.trim().is_empty() {
        return Err(bad("it has no id or no title"));
    }
    let blocks = blocks_of(body);
    let mut text = String::new();
    for block in &blocks {
        match block {
            Block::Heading { text: heading } => push_words(&mut text, heading),
            Block::Paragraph { spans } => spans.iter().for_each(|s| push_words(&mut text, &s.text)),
            Block::Steps { items } | Block::Points { items } => items
                .iter()
                .flatten()
                .for_each(|s| push_words(&mut text, &s.text)),
        }
    }
    for asked in &front.asks {
        push_words(&mut text, asked);
    }
    Ok(Article {
        id: front.id,
        lang: front.lang,
        module: front.module,
        title: front.title,
        screens: front.screens,
        blocks,
        asks: front.asks,
        text,
    })
}

fn push_words(into: &mut String, words: &str) {
    if !into.is_empty() {
        into.push(' ');
    }
    into.push_str(words);
}

/// The body, as blocks: a line starting `## ` is a heading, `1. ` a step,
/// `- ` a point, and lines between blank ones a paragraph.
fn blocks_of(body: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let flush = |paragraph: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph {
                spans: spans_of(&paragraph.join(" ")),
            });
            paragraph.clear();
        }
    };
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            flush(&mut paragraph, &mut blocks);
            continue;
        }
        if let Some(heading) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
        {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading {
                text: heading.trim().to_string(),
            });
        } else if let Some(point) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            flush(&mut paragraph, &mut blocks);
            match blocks.last_mut() {
                Some(Block::Points { items }) => items.push(spans_of(point)),
                _ => blocks.push(Block::Points {
                    items: vec![spans_of(point)],
                }),
            }
        } else if let Some(step) = step_of(line) {
            flush(&mut paragraph, &mut blocks);
            match blocks.last_mut() {
                Some(Block::Steps { items }) => items.push(spans_of(step)),
                _ => blocks.push(Block::Steps {
                    items: vec![spans_of(step)],
                }),
            }
        } else {
            paragraph.push(line);
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

/// `3. Save.` is a step; `3.5 kg` is not.
pub(super) fn step_of(line: &str) -> Option<&str> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    line[digits..].strip_prefix(". ")
}

/// Bold words are between `**` and `**`; nothing else is markup.
fn spans_of(text: &str) -> Vec<Span> {
    text.split("**")
        .enumerate()
        .filter(|(_, piece)| !piece.is_empty())
        .map(|(at, piece)| Span {
            text: piece.to_string(),
            strong: at % 2 == 1,
        })
        .collect()
}
