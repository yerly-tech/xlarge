//! The model, behind a trait of our own (spec 033).
//!
//! A provider is whatever answers a conversation with words or with tools to
//! call. The clients for real providers stay behind this trait, so their
//! breaking minors stop here; every test talks to `Scripted`, which answers
//! from a script and keeps everything it was sent, so a test can look for a
//! row's value in it and no test calls a provider.

use std::collections::VecDeque;
use std::sync::Mutex;

use futures::future::BoxFuture;
use serde::Serialize;

use crate::error::{AppError, Result};

/// A tool the model may ask for: an action of the registry, by its name, with
/// the line that tells the model what it does.
#[derive(Debug, Clone, Serialize)]
pub struct Tool {
    pub name: String,
    pub summary: String,
    /// What it is given, as a JSON schema; an object of anything until actions
    /// declare their input.
    pub input: serde_json::Value,
}

/// A tool the model asked for, with what it should be given.
#[derive(Debug, Clone, Serialize)]
pub struct Call {
    /// The model's own name for this call, so its answer can be matched to it.
    pub id: String,
    pub tool: String,
    pub input: serde_json::Value,
    /// What the provider needs back with this call's answer (its own id for
    /// it), kept by the provider's adapter and never sent anywhere else.
    #[serde(skip)]
    pub carried: Option<serde_json::Value>,
}

/// One turn of a conversation, as the model is sent it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "from", rename_all = "lowercase")]
pub enum Said {
    /// The person's own words.
    Person { words: String },
    /// What the model answered before: words, tools to call, or both.
    Model {
        words: Option<String>,
        calls: Vec<Call>,
    },
    /// What the model is told of one call, as the workspace's level allows
    /// (`turn::told`): never more, and at the default nothing a tool answered.
    Tool {
        call: String,
        told: serde_json::Value,
    },
    /// The person's words with a picture beside them (spec 113: a receipt to
    /// read). What a script keeps of it is its type and size, never its bytes.
    Looking {
        words: String,
        media_type: String,
        bytes: usize,
        #[serde(skip)]
        base64: String,
    },
}

/// Everything one call to a model carries.
#[derive(Debug, Clone, Serialize)]
pub struct Asked {
    pub instructions: &'static str,
    /// What the workspace adds after the product's own instructions, never
    /// instead of them (spec 095): its owner's instructions and what the
    /// person asked the assistant to remember.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub tools: Vec<Tool>,
    pub said: Vec<Said>,
    /// What this run's leak guard knows (spec 148, part H): the values tools
    /// answered, the workspace's display names, and the product text it
    /// exempts. Never serialized to a provider; the wire reads it to check
    /// every byte before sending.
    #[serde(skip)]
    pub guard: Option<std::sync::Arc<super::guard::Run>>,
}

/// What a model answered: words for the person, tools to call, or both; and
/// how many tokens went each way, for the log line.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub words: Option<String>,
    pub calls: Vec<Call>,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

impl Reply {
    /// A reply that asks for one tool.
    pub fn calling(tool: &str, input: serde_json::Value) -> Self {
        Self {
            calls: vec![Call {
                id: crate::ids::new_id(),
                tool: tool.to_string(),
                input,
                carried: None,
            }],
            ..Self::default()
        }
    }

    /// A reply that ends the conversation with words for the person.
    pub fn saying(words: &str) -> Self {
        Self {
            words: Some(words.to_string()),
            ..Self::default()
        }
    }
}

/// Whatever answers a conversation: a real provider or the script.
pub trait Provider: Send + Sync {
    fn reply<'a>(&'a self, asked: &'a Asked) -> BoxFuture<'a, Result<Reply>>;
}

/// One line of a script: what the model answers, from what it was sent — so a
/// script can hand back the reference it was told, as a model would.
pub type Line = Box<dyn Fn(&Asked) -> Reply + Send + Sync>;

/// The fake provider: answers from a script, in order, and keeps everything it
/// was sent as the text a provider would have read.
#[derive(Default)]
pub struct Scripted {
    lines: Mutex<VecDeque<Line>>,
    sent: Mutex<Vec<String>>,
}

impl std::fmt::Debug for Scripted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scripted").finish_non_exhaustive()
    }
}

impl Scripted {
    /// A script that answers the same whatever it is sent.
    pub fn new(replies: Vec<Reply>) -> Self {
        Self::answering(
            replies
                .into_iter()
                .map(|reply| Box::new(move |_: &Asked| reply.clone()) as Line)
                .collect(),
        )
    }

    /// A script whose lines read what they were sent.
    pub fn answering(lines: Vec<Line>) -> Self {
        Self {
            lines: Mutex::new(lines.into()),
            sent: Mutex::new(Vec::new()),
        }
    }

    /// Everything it was sent, one conversation so far per call.
    pub fn sent(&self) -> Vec<String> {
        self.sent
            .lock()
            .map(|sent| sent.clone())
            .unwrap_or_default()
    }
}

impl Asked {
    /// What a provider is told first: the product's instructions, then the
    /// workspace's, in that order.
    pub fn preamble(&self) -> String {
        match self.workspace.as_deref().map(str::trim) {
            Some(workspace) if !workspace.is_empty() => {
                [self.instructions, "\n\n", workspace].concat()
            }
            _ => self.instructions.to_string(),
        }
    }

    /// What the model was told of the last tool it called, if that is what
    /// it was sent last.
    pub fn last_told(&self) -> Option<&serde_json::Value> {
        match self.said.last() {
            Some(Said::Tool { told, .. }) => Some(told),
            _ => None,
        }
    }
}

impl Provider for Scripted {
    fn reply<'a>(&'a self, asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async move {
            let text = serde_json::to_string(asked)
                .map_err(|_| AppError::internal("agents.not_sendable"))?;
            if let Ok(mut sent) = self.sent.lock() {
                sent.push(text);
            }
            let line = self
                .lines
                .lock()
                .map_err(|_| AppError::internal("agents.script_poisoned"))?
                .pop_front()
                .ok_or_else(|| AppError::internal("agents.script_ran_out"))?;
            let mut reply = line(asked);
            reply.tokens_in = reply.tokens_in.max(1);
            reply.tokens_out = reply.tokens_out.max(1);
            Ok(reply)
        })
    }
}
