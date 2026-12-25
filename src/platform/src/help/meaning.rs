use crate::error::{AppError, Result};

/// How near two texts are in meaning: a cosine, a coordinate of a vector.
/// Never an amount of anything, never added up and never shown, which is why
/// it may be a float (`tests/numbers.rs`).
pub type Nearness = f32;

/// Which model made a vector (spec 148, part E): its name, its revision and
/// how many numbers it answers with. A vector is only compared with another
/// made by the same three, so a model can be swapped without mixing two
/// spaces, and the rows still on the old one are found and made again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelId {
    pub name: String,
    pub revision: String,
    pub dimension: usize,
}

impl ModelId {
    pub fn new(name: impl Into<String>, revision: impl Into<String>, dimension: usize) -> Self {
        Self {
            name: name.into(),
            revision: revision.into(),
            dimension,
        }
    }

    /// The name a log line and a stored row say, revision and all.
    pub fn named(&self) -> String {
        if self.revision.is_empty() {
            self.name.clone()
        } else {
            format!("{}@{}", self.name, self.revision)
        }
    }
}

/// What turns a text into a vector whose cosine with another's says how near
/// the two are in meaning (spec 036, task 9). The server holds the model
/// (`xlarge-meaning`), or asks the meaning service on its network; the
/// platform knows only this.
pub trait Embedder: Send + Sync {
    /// A unit vector for a text.
    fn embed(&self, text: &str) -> Result<Vec<Nearness>>;

    /// A text somebody searched with, where the model was trained to read a
    /// query differently from a record (Qwen3, spec 148, part E). The same as
    /// [`embed`](Self::embed) for a model with no instruction.
    fn embed_query(&self, text: &str) -> Result<Vec<Nearness>> {
        self.embed(text)
    }

    /// The model that made the vectors. Never assumed from the length of a
    /// vector: two models can share a dimension.
    fn model(&self) -> ModelId;

    /// Several texts, in one call where the embedder has a service to ask. A
    /// record's vector; a query is asked one at a time.
    fn embed_many(&self, texts: &[&str]) -> Result<Vec<Vec<Nearness>>> {
        texts.iter().map(|text| self.embed(text)).collect()
    }

    /// Several queries, in one call where the embedder has a service to ask.
    fn embed_queries(&self, texts: &[&str]) -> Result<Vec<Vec<Nearness>>> {
        texts.iter().map(|text| self.embed_query(text)).collect()
    }
}

/// The shared meaning service on the server (spec 148, part E): one model in one
/// container, answering `POST /embed {texts:[...]}` for every XL server on the
/// network. A server started without it, or with it down, has no embedder at
/// all and searches by words alone.
pub struct RemoteEmbedder {
    client: reqwest::blocking::Client,
    url: String,
    /// One query is a person waiting at a search box: short. A batch is the
    /// background index: it may take a minute.
    query_timeout: std::time::Duration,
    batch_timeout: std::time::Duration,
    model: std::sync::RwLock<ModelId>,
}

/// A search box waits no longer than this for the service's answer.
const QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The background index may run a batch of texts for a minute.
const BATCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(serde::Deserialize)]
struct RemoteReply {
    model: String,
    #[serde(default)]
    revision: String,
    dimension: usize,
    vectors: Vec<Vec<Nearness>>,
}

/// What a text is to the model: a query is read with the model's instruction,
/// a record as it is (spec 148, part E). The service names it so that a model
/// that reads the two differently is asked the right way.
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Query,
    Document,
}

impl RemoteEmbedder {
    /// Open against the service, with one small text asked as a probe: a
    /// service that is not there is answered here, at boot, and the server
    /// carries on by its words alone.
    pub fn open(url: &str) -> Result<Self> {
        Self::open_with_timeouts(url, QUERY_TIMEOUT, BATCH_TIMEOUT)
    }

    /// The same, with the two timeouts given: a test needs them short, and a
    /// probe is a query, so it waits the query's time.
    pub fn open_with_timeouts(
        url: &str,
        query_timeout: std::time::Duration,
        batch_timeout: std::time::Duration,
    ) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .no_gzip()
            .timeout(batch_timeout)
            .build()
            .map_err(|err| AppError::internal("meaning.failed").with("because", err.to_string()))?;
        let url = url.trim().trim_end_matches('/').to_string();
        let probe = Self {
            client,
            url,
            query_timeout,
            batch_timeout,
            // Replaced by the answer below; never read in between.
            model: std::sync::RwLock::new(ModelId::new("", "", 0)),
        };
        let (model, _) = probe.ask(&["probe"], probe.query_timeout, Kind::Query)?;
        *probe.model.write().expect("the model slot") = model;
        Ok(probe)
    }

    fn ask(
        &self,
        texts: &[&str],
        timeout: std::time::Duration,
        kind: Kind,
    ) -> Result<(ModelId, Vec<Vec<Nearness>>)> {
        let body = serde_json::to_vec(&serde_json::json!({ "texts": texts, "kind": kind }))
            .map_err(|_| AppError::internal("meaning.failed"))?;
        let answer = self
            .client
            .post(format!("{}/embed", self.url))
            .timeout(timeout)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .map_err(|err| AppError::internal("meaning.failed").with("because", err.to_string()))?;
        if !answer.status().is_success() {
            return Err(AppError::internal("meaning.failed")
                .with("status", answer.status().as_u16().to_string()));
        }
        let reply: RemoteReply = answer
            .json()
            .map_err(|err| AppError::internal("meaning.failed").with("because", err.to_string()))?;
        if reply.vectors.len() != texts.len()
            || reply
                .vectors
                .iter()
                .any(|vector| vector.len() != reply.dimension)
        {
            return Err(AppError::internal("meaning.failed"));
        }
        let model = ModelId::new(reply.model, reply.revision, reply.dimension);
        *self.model.write().expect("the model slot") = model.clone();
        Ok((model, reply.vectors))
    }
}

impl Embedder for RemoteEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<Nearness>> {
        let (_, mut vectors) = self.ask(&[text], self.query_timeout, Kind::Document)?;
        vectors
            .pop()
            .ok_or_else(|| AppError::internal("meaning.failed"))
    }

    fn embed_query(&self, text: &str) -> Result<Vec<Nearness>> {
        let (_, mut vectors) = self.ask(&[text], self.query_timeout, Kind::Query)?;
        vectors
            .pop()
            .ok_or_else(|| AppError::internal("meaning.failed"))
    }

    fn model(&self) -> ModelId {
        self.model.read().expect("the model slot").clone()
    }

    fn embed_many(&self, texts: &[&str]) -> Result<Vec<Vec<Nearness>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        self.ask(texts, self.batch_timeout, Kind::Document)
            .map(|(_, vectors)| vectors)
    }
}

#[cfg(test)]
#[path = "../../../http_settings.rs"]
mod http_settings;

#[tokio::test]
async fn http_settings_are_explicit() {
    http_settings::check(async |url| {
        tokio::task::spawn_blocking(move || {
            let _ = RemoteEmbedder::open(&url);
        })
        .await
        .unwrap();
    })
    .await;
}
