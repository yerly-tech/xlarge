use std::collections::{BTreeMap, HashMap, HashSet};

use crate::error::{AppError, Result};

use super::article::{Article, Block, parse};
use super::meaning::{Embedder, Nearness};
use super::search::{Fit, Root, fit_of, root_of, tokens, words_of};
use super::{FALLBACK, SHORTEST_WORD};

/// Only the nearest few articles can join the matches found by word.
const MEANING_DEPTH: usize = 5;

/// Below this nearest cosine, use word search alone (ADR 0034).
const MEANING_FLOOR: Nearness = 0.80;

/// Whether a meaning failure has already been said. One line, not one per
/// query: a service that is down stays down until somebody starts it.
static MEANING_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// One vector for the title with its examples, and one per example.
struct Meaning {
    embedder: std::sync::Arc<dyn Embedder>,
    /// (article id, language, vector).
    vectors: Vec<(String, String, Vec<Nearness>)>,
}

/// Every article of a build. Search walks these; it does not keep a second
/// index (spec 154).
pub struct Library {
    /// By id, then by language.
    articles: BTreeMap<String, HashMap<String, Article>>,
    /// Search by meaning, where the server has the model.
    meaning: Option<Meaning>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library")
            .field("articles", &self.articles.len())
            .finish()
    }
}

impl Library {
    /// Read every article. Two articles with one id in one language are
    /// refused, as an article that does not read is.
    pub async fn open(sources: &[&str]) -> Result<Self> {
        let mut articles: BTreeMap<String, HashMap<String, Article>> = BTreeMap::new();
        for source in sources {
            let article = parse(source)?;
            let languages = articles.entry(article.id.clone()).or_default();
            if languages.contains_key(&article.lang) {
                return Err(AppError::internal("help.bad_article").with(
                    "because",
                    format!("{} is written twice in {}", article.id, article.lang),
                ));
            }
            languages.insert(article.lang.clone(), article);
        }
        Ok(Self {
            articles,
            meaning: None,
        })
    }

    /// Read the examples together for context and separately so a close
    /// match to a single question counts. A search embeds only the query.
    pub async fn open_with_meaning(
        sources: &[&str],
        embedder: std::sync::Arc<dyn Embedder>,
    ) -> Result<Self> {
        let mut library = Self::open(sources).await?;
        let mut units: Vec<(String, String, String)> = Vec::new();
        for article in library.every_version() {
            let context = if article.asks.is_empty() {
                article
                    .blocks
                    .iter()
                    .find_map(|block| match block {
                        Block::Paragraph { spans } => Some(
                            spans
                                .iter()
                                .map(|span| span.text.as_str())
                                .collect::<String>(),
                        ),
                        _ => None,
                    })
                    .unwrap_or_default()
            } else {
                article.asks.join(". ")
            };
            units.push((
                article.id.clone(),
                article.lang.clone(),
                format!("{}. {context}", article.title),
            ));
            for asked in &article.asks {
                units.push((article.id.clone(), article.lang.clone(), asked.clone()));
            }
        }
        let worker = embedder.clone();
        let vectors = tokio::task::spawn_blocking(move || {
            units
                .into_iter()
                .map(|(id, lang, text)| Ok((id, lang, worker.embed(&text)?)))
                .collect::<Result<Vec<_>>>()
        })
        .await
        .map_err(|_| AppError::internal("help.meaning_failed"))??;
        library.meaning = Some(Meaning { embedder, vectors });
        Ok(library)
    }

    /// One article in a language, or in the fallback when it has not been
    /// written in that one.
    pub fn article(&self, id: &str, lang: &str) -> Option<&Article> {
        let languages = self.articles.get(id)?;
        languages
            .get(lang)
            .or_else(|| languages.get(FALLBACK))
            .or_else(|| languages.values().next())
    }

    /// Every article, once each, in a language as far as it is written in it.
    pub fn all(&self, lang: &str) -> Vec<&Article> {
        self.articles
            .keys()
            .filter_map(|id| self.article(id, lang))
            .collect()
    }

    /// Every article in every language, for the build's own tests.
    pub fn every_version(&self) -> impl Iterator<Item = &Article> {
        self.articles.values().flat_map(HashMap::values)
    }

    /// The articles that answer a query, best first, as a person is shown
    /// them: the full-text list alone, or, where the server has the model,
    /// the full-text list and the meaning list merged (spec 036, task 9).
    pub async fn search(&self, query: &str, lang: &str) -> Result<Vec<&Article>> {
        let lang = if crate::i18n::LANGUAGES.contains(&lang) {
            lang
        } else {
            FALLBACK
        };
        let terms = words_of(lang, query);
        let (words, titles) = self.search_words(&terms, lang);
        let Some(meaning) = &self.meaning else {
            return Ok(words);
        };
        // The query's vector, off the threads that answer requests: a few
        // milliseconds of arithmetic. A service that has gone down, or a model
        // that fails, leaves the full-text list alone: the person still gets
        // an answer, and the line is said once.
        let embedder = meaning.embedder.clone();
        let asked = query.to_string();
        let wanted = match tokio::task::spawn_blocking(move || embedder.embed_query(&asked)).await {
            Ok(Ok(vector)) => vector,
            Ok(Err(err)) => {
                if !MEANING_FAILED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(code = %err.code, "search by meaning is off; the help is searched by its words alone");
                }
                return Ok(words);
            }
            Err(_) => {
                if !MEANING_FAILED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(
                        "search by meaning is off; the help is searched by its words alone"
                    );
                }
                return Ok(words);
            }
        };
        let mut nearest: HashMap<&str, Nearness> = HashMap::new();
        for (id, written_in, vector) in &meaning.vectors {
            if written_in != lang {
                continue;
            }
            let near: Nearness = wanted.iter().zip(vector).map(|(a, b)| a * b).sum();
            let held = nearest.entry(id.as_str()).or_insert(Nearness::MIN);
            *held = held.max(near);
        }
        let mut by_meaning: Vec<(&str, Nearness)> = nearest.into_iter().collect();
        by_meaning.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        if by_meaning
            .first()
            .is_none_or(|(_, near)| *near < MEANING_FLOOR)
        {
            return Ok(words);
        }

        // A complete title match or a distinctive example is stronger
        // evidence than a paraphrase. An incidental word deep in a long
        // article used to lift even the fifth neighbour above the first.
        let examples = matching_examples(&words, lang, &terms);
        let close = by_meaning
            .iter()
            .take(MEANING_DEPTH)
            .filter_map(|(id, _)| self.article(id, lang));
        let mut seen = HashSet::new();
        Ok(words[..titles]
            .iter()
            .copied()
            .chain(examples)
            .chain(close)
            .chain(words.iter().copied())
            .filter(|article| seen.insert(&article.id))
            .collect())
    }

    /// Count each matching word once and each title match twice. Break
    /// ties by title matches and total root length. For a single search
    /// term prefer the whole word where it matched. Then the title with a word
    /// that begins as an unmatched one does ("keserim", "kesmek"), and last the
    /// id.
    /// Return the length of the leading run of titles matching every root.
    fn search_words(&self, terms: &[String], lang: &str) -> (Vec<&Article>, usize) {
        let roots: Vec<Root> = terms
            .iter()
            .map(|word| root_of(lang, word))
            .filter(|root| root.start.chars().count() >= SHORTEST_WORD)
            .collect();
        if roots.is_empty() {
            return (Vec::new(), 0);
        }
        let mut ranked: Vec<(Rank, &Article)> = Vec::new();
        for article in self.all(lang) {
            let title = tokens(lang, &article.title);
            let body = tokens(lang, &article.text);
            let mut rank = Rank::default();
            for root in &roots {
                let best = |words: &[String]| {
                    words
                        .iter()
                        .filter_map(|word| fit_of(lang, word, root))
                        .max()
                };
                let title_fit = best(&title);
                if title_fit.is_none() {
                    let begins: String = root.start.chars().take(SHORTEST_WORD).collect();
                    rank.near += usize::from(title.iter().any(|word| word.starts_with(&begins)));
                }
                let Some(fit) = title_fit.or_else(|| best(&body)) else {
                    continue;
                };
                let titled = usize::from(title_fit.is_some());
                rank.words += 1 + titled;
                rank.titled += titled;
                rank.score += root.start.chars().count();
                rank.whole = roots.len() == 1 && fit == Fit::Whole;
            }
            if rank.words > 0 {
                ranked.push((rank, article));
            }
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        let titles = ranked.partition_point(|(rank, _)| rank.titled == roots.len());
        (
            ranked.into_iter().map(|(_, article)| article).collect(),
            titles,
        )
    }
}

/// Two different words in the examples, or one word found in the examples
/// of only one article. Count whole words here, since even a short prefix
/// can match dozens of unrelated articles. Keep word rank for ties.
fn matching_examples<'a>(words: &[&'a Article], lang: &str, terms: &[String]) -> Vec<&'a Article> {
    let mut terms = tokens(lang, &terms.join(" "));
    terms.sort_unstable();
    terms.dedup();
    let mut frequency = vec![0; terms.len()];
    let mut ranked = Vec::new();
    for article in words {
        let examples = tokens(lang, &article.asks.join(" "));
        let mut hits = Vec::new();
        for (index, term) in terms.iter().enumerate() {
            if examples.contains(term) {
                frequency[index] += 1;
                hits.push(index);
            }
        }
        if !hits.is_empty() {
            ranked.push((hits, *article));
        }
    }
    ranked.retain(|(hits, _)| hits.len() >= 2 || frequency[hits[0]] == 1);
    ranked.sort_by_key(|(hits, _)| std::cmp::Reverse(hits.len()));
    ranked.into_iter().map(|(_, article)| article).collect()
}

/// How well an article answers a query, compared field by field in this order.
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    words: usize,
    titled: usize,
    score: usize,
    whole: bool,
    /// Words not in the title, where a title word begins with the same letters.
    near: usize,
}
