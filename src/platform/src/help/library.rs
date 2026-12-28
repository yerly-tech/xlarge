use std::collections::{BTreeMap, HashMap};

use crate::error::{AppError, Result};

use super::article::{Article, Block, parse};
use super::meaning::{Embedder, Nearness};
use super::search::{Fit, Root, fit_of, root_of, tokens, words_of};
use super::{FALLBACK, SHORTEST_WORD};

/// How the full-text list and the meaning list are merged into the one a
/// person is shown: reciprocal rank fusion, each list's rank `r` adding
/// `weight / (FUSION_K + r)`. Measured on the thirty frozen Turkish questions
/// (ADR 0034): equal weights put 17 in the first three, meaning at one and a
/// half and its first five put 18, and no setting tried put more.
const FUSION_K: Nearness = 60.0;
const MEANING_WEIGHT: Nearness = 1.5;
const MEANING_DEPTH: usize = 5;

/// Below this cosine for the nearest article, a query is taken to be about
/// nothing the articles say, and meaning adds nothing. Measured: the nearest
/// article to every one of the thirty questions was at 0.826 or more; to
/// "kediler ne yer" 0.838, to two other questions about nothing here 0.799
/// and 0.766. It keeps every real question and some unrelated ones out.
const MEANING_FLOOR: Nearness = 0.80;

/// Whether a meaning failure has already been said. One line, not one per
/// query: a service that is down stays down until somebody starts it.
static MEANING_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The vectors of every article: its title and first paragraph, and each of
/// its example questions, one vector each.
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

    /// The same, searched by meaning too: every article's title and first
    /// paragraph, and each of its example questions, turned into a vector
    /// now, so a search turns only the query into one.
    pub async fn open_with_meaning(
        sources: &[&str],
        embedder: std::sync::Arc<dyn Embedder>,
    ) -> Result<Self> {
        let mut library = Self::open(sources).await?;
        let mut units: Vec<(String, String, String)> = Vec::new();
        for article in library.every_version() {
            let first = article.blocks.iter().find_map(|block| match block {
                Block::Paragraph { spans } => Some(
                    spans
                        .iter()
                        .map(|span| span.text.as_str())
                        .collect::<Vec<_>>()
                        .join(""),
                ),
                _ => None,
            });
            units.push((
                article.id.clone(),
                article.lang.clone(),
                format!("{}. {}", article.title, first.unwrap_or_default()),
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
        let words = self.search_words(query, lang);
        let Some(meaning) = &self.meaning else {
            return Ok(words);
        };
        let lang = if crate::i18n::LANGUAGES.contains(&lang) {
            lang
        } else {
            FALLBACK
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
            by_meaning.clear();
        }
        let mut fused: HashMap<String, Nearness> = HashMap::new();
        for (rank, article) in words.iter().enumerate() {
            *fused.entry(article.id.clone()).or_default() +=
                1.0 / (FUSION_K + rank as Nearness + 1.0);
        }
        for (rank, (id, _)) in by_meaning.iter().take(MEANING_DEPTH).enumerate() {
            *fused.entry((*id).to_string()).or_default() +=
                MEANING_WEIGHT / (FUSION_K + rank as Nearness + 1.0);
        }
        let mut ranked: Vec<(String, Nearness)> = fused.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(ranked
            .iter()
            .filter_map(|(id, _)| self.article(id, lang))
            .collect())
    }

    // turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
    /// The articles a query's words are in, best first: the full-text half. Each word is looked for
    /// by its stem and by its plain letters; an article ranks by how many of
    /// the words it holds, then by how many of them are in its title, then by
    /// how well. The title comes before the score because an article that
    /// mentions "iade" on every line is not the one called "Müşteri
    /// iadesini kaydetmek". Articles still equal stand by how whole the words
    /// are, in the title and then in the text, and by how often they are said.
    fn search_words(&self, query: &str, lang: &str) -> Vec<&Article> {
        let lang = if crate::i18n::LANGUAGES.contains(&lang) {
            lang
        } else {
            FALLBACK
        };
        let roots: Vec<Root> = words_of(lang, query)
            .into_iter()
            .map(|word| root_of(lang, &word))
            .filter(|root| root.start.chars().count() >= SHORTEST_WORD)
            .collect();
        if roots.is_empty() {
            return Vec::new();
        }
        let mut ranked: Vec<(Rank, &Article)> = Vec::new();
        for article in self.all(lang) {
            let title = tokens(lang, &article.title);
            let body = tokens(lang, &article.text);
            let mut rank = Rank::default();
            for root in &roots {
                let fits = |words: &[String]| -> Vec<Fit> {
                    words
                        .iter()
                        .filter_map(|word| fit_of(lang, word, root))
                        .collect()
                };
                let (in_title, in_body) = (fits(&title), fits(&body));
                if in_title.is_empty() && in_body.is_empty() {
                    continue;
                }
                let titled = usize::from(!in_title.is_empty());
                let best = |fits: &[Fit]| fits.iter().max().map_or(0, |fit| *fit as usize);
                // A word in the title counts twice: once for being in the
                // article, and again for saying what the article is for.
                rank.words += 1 + titled;
                rank.titled += titled;
                rank.score += root.start.chars().count();
                rank.title_fit += best(&in_title);
                rank.body_fit += best(&in_body);
                rank.said += in_title.len() + in_body.len();
            }
            if rank.words > 0 {
                ranked.push((rank, article));
            }
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        ranked.into_iter().map(|(_, article)| article).collect()
    }
}

/// How well an article answers a query, compared field by field in this order.
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    words: usize,
    titled: usize,
    score: usize,
    title_fit: usize,
    body_fit: usize,
    said: usize,
}
