//! The real providers, through rig (spec 033), behind our `Provider` trait.
//!
//! rig speaks to an OpenAI-compatible endpoint (a local Ollama or vLLM, and
//! most cloud providers) through its Chat Completions client, and to
//! Anthropic's API through its own; measured on rig 0.47.2. It never opens a
//! connection of its own: its client trait is answered by `Wire`, which sends
//! a cloud provider's calls through the egress rule (ADR 0016, only `https` to
//! the address the workspace chose, checked at every call) and a local model's
//! only to the address the server's operator named.
//!
//! A provider's tool names allow letters, digits, `_` and `-`, so an action's
//! name travels with its dot written `__` (`sales__create_quote`) and is read
//! back the same way.

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use futures::future::BoxFuture;
use rig_core::completion::{CompletionRequest, ToolDefinition};
use rig_core::error::ProviderError;
use rig_core::http_client::{self, HttpClientExt, LazyBody, MultipartForm, Request, Response};
use rig_core::message::{
    AssistantContent, AssistantMessage, CallId, ImageMediaType, Message, ToolCall, ToolFunction,
    ToolName, ToolResultContent, UserContent,
};

use super::Shape;
use super::guard;
use super::provider::{Asked, Call, Provider, Reply, Said};
use crate::egress::Egress;
use crate::error::{AppError, Result};

/// The most a model may write in one answer unless the caller says otherwise.
/// Anthropic asks for a number; a draft quote's tool calls need far less.
const MOST_TOKENS: u64 = 2048;

/// Where a provider's calls go, and the only place they may.
#[derive(Clone, Default)]
pub struct Wire {
    route: Option<Route>,
    /// Headers every call carries, such as the company model's own user agent
    /// and its workspace session. They replace what rig wrote under the same
    /// name.
    headers: Vec<(String, String)>,
    /// The run this provider is answering, when it has one: the leak guard
    /// reads it for every byte before the bytes leave (spec 148).
    run: Arc<Mutex<Option<Arc<guard::Run>>>>,
}

#[derive(Clone)]
enum Route {
    /// A cloud provider, through the egress rule.
    Cloud(Egress),
    /// A model the server's operator named, at its address and under it.
    Inside { egress: Egress, base: String },
}

impl std::fmt::Debug for Wire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.route {
            Some(Route::Cloud(_)) => "Wire(cloud)",
            Some(Route::Inside { .. }) => "Wire(inside)",
            None => "Wire(nowhere)",
        })
    }
}

impl Wire {
    pub fn cloud(egress: Egress) -> Self {
        Self {
            route: Some(Route::Cloud(egress)),
            headers: Vec::new(),
            run: Arc::default(),
        }
    }

    pub fn inside(egress: Egress, base: &str) -> Self {
        Self {
            route: Some(Route::Inside {
                egress,
                base: base.to_string(),
            }),
            headers: Vec::new(),
            run: Arc::default(),
        }
    }

    /// Headers every call of this wire carries, replacing rig's own under the
    /// same name. The company model's user agent and session go this way.
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.headers = headers;
        self
    }

    /// The run this wire is answering, so the guard knows what must not
    /// leave. Rig reads it from the request's `Asked`; a wire reused for
    /// another run carries that run's instead.
    fn carry(&self, run: Option<Arc<guard::Run>>) {
        if let Ok(mut carried) = self.run.lock() {
            *carried = run;
        }
    }

    fn with_our_headers(&self, headers: &mut Vec<(String, String)>) {
        for (name, value) in &self.headers {
            match headers
                .iter_mut()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
            {
                Some((_, written)) => *written = value.clone(),
                None => headers.push((name.clone(), value.clone())),
            }
        }
    }

    async fn send_bytes(
        &self,
        method: &str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<crate::egress::Answer> {
        // The one gate every provider's bytes pass, whichever route they take
        // (spec 148, part H). Nothing is sent when the guard finds a value,
        // a name or a pattern it must not. A call that carries no run still
        // passes the patterns: no provider path skips the gate.
        let run = self
            .run
            .lock()
            .ok()
            .and_then(|run| run.clone())
            .unwrap_or_else(guard::Run::blank);
        let session = self.headers.iter().find_map(|(name, value)| {
            name.eq_ignore_ascii_case("x-opencode-session")
                .then_some(value.as_str())
        });
        guard::inspect(&run, url, &headers, &body, session).await?;
        let method: &'static str = match method {
            "POST" => "POST",
            "GET" => "GET",
            _ => return Err(AppError::new("agents.provider_failed")),
        };
        match &self.route {
            Some(Route::Cloud(egress)) => {
                egress
                    .call_within(method, url, headers, body, crate::egress::MODEL_TIME_LIMIT)
                    .await
            }
            Some(Route::Inside { egress, base }) => {
                egress.call_inside(base, method, url, headers, body).await
            }
            None => Err(AppError::new("egress.address_refused")),
        }
    }
}

/// A failure on the wire, as rig carries it: the code, never a body.
#[must_use]
#[derive(Debug)]
struct Failed(String);

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failed {}

fn failed(code: impl Into<String>) -> http_client::Error {
    http_client::Error::permanent(Failed(code.into()))
}

impl HttpClientExt for Wire {
    fn send(
        &self,
        req: Request<Bytes>,
    ) -> impl Future<Output = http_client::Result<Response<LazyBody>>> + Send + 'static {
        let wire = self.clone();
        let (parts, body) = req.into_parts();
        async move {
            let mut headers: Vec<(String, String)> = parts
                .headers
                .iter()
                .filter_map(|(name, value)| {
                    value
                        .to_str()
                        .ok()
                        .map(|value| (name.to_string(), value.to_string()))
                })
                .collect();
            wire.with_our_headers(&mut headers);
            let answer = wire
                .send_bytes(
                    parts.method.as_str(),
                    &parts.uri.to_string(),
                    headers,
                    body.to_vec(),
                )
                .await
                .map_err(|err| failed(err.code))?;
            let status = http::StatusCode::from_u16(answer.status)
                .map_err(|_| failed("agents.provider_failed"))?;
            if !status.is_success() {
                // The body is not kept: a provider's refusal can quote what it
                // was sent, and what it was sent is never written down.
                return Err(http_client::Error::non_success_with_details(
                    status,
                    http::HeaderMap::new(),
                    String::new(),
                ));
            }
            let bytes = Bytes::from(answer.body);
            let lazy: LazyBody = Box::pin(async move { Ok(bytes) });
            Response::builder()
                .status(status)
                .body(lazy)
                .map_err(http_client::Error::Protocol)
        }
    }

    #[allow(
        clippy::manual_async_fn,
        reason = "rig's trait asks for a future that is 'static, which an async fn taking &self is not"
    )]
    fn send_multipart(
        &self,
        _req: Request<MultipartForm>,
    ) -> impl Future<Output = http_client::Result<Response<LazyBody>>> + Send + 'static {
        async { Err(failed("agents.not_supported")) }
    }

    #[allow(
        clippy::manual_async_fn,
        reason = "rig's trait asks for a future that is 'static, which an async fn taking &self is not"
    )]
    fn send_streaming(
        &self,
        _req: Request<Bytes>,
    ) -> impl Future<Output = http_client::Result<http_client::StreamingResponse>> + Send {
        async { Err(failed("agents.not_supported")) }
    }
}

/// A model, as rig reaches it.
pub struct RigProvider {
    shape: Shape,
    wire: Wire,
    base_url: String,
    key: Option<String>,
    model: String,
    max_tokens: u64,
}

impl RigProvider {
    pub fn new(shape: Shape, wire: Wire, base_url: &str, key: Option<String>, model: &str) -> Self {
        Self {
            shape,
            wire,
            base_url: base_url.trim_end_matches('/').to_string(),
            key,
            model: model.to_string(),
            max_tokens: MOST_TOKENS,
        }
    }

    /// The most this model may write in one answer. The company model's
    /// ceiling is its setting, because a reasoning model's thinking is spent
    /// from the same number.
    pub fn with_max_tokens(mut self, max_tokens: u64) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    async fn complete(&self, asked: &Asked) -> Result<rig_core::completion::CompletionResponse> {
        // What this call may say: the product's own instructions and the
        // tools' names, descriptions and shapes are known text; the guard
        // exempts exactly those segments. The workspace's own instructions,
        // the person's words, the history and the tool results are not.
        self.wire.carry(asked.guard.clone());
        if let Some(run) = &asked.guard {
            run.clear_refused();
            run.allow(asked.instructions);
            for tool in &asked.tools {
                run.allow(&tool.name);
                // On the wire a dot is written `__`; the body carries that
                // spelling, and a tool value must not be "found" inside it.
                run.allow(&on_the_wire(&tool.name));
                run.allow(&tool.summary);
                run.allow(&tool.input.to_string());
            }
            // The ceiling is the server's number, not one of the workspace's
            // values; a short value such as a quote's `000` must not be found
            // in it.
            run.allow(&format!("\"max_tokens\":{}", self.max_tokens));
        }
        let (history, prompt) = conversation(asked)?;
        let mut tools = Vec::new();
        for tool in &asked.tools {
            let name = ToolName::new(on_the_wire(&tool.name))
                .map_err(|_| AppError::new("agents.provider_failed"))?;
            tools.push(ToolDefinition::new(
                name,
                tool.summary.clone(),
                tool.input.clone(),
            ));
        }
        let request = CompletionRequest::new(prompt)
            .preamble(asked.preamble())
            .messages(history)
            .tools(tools)
            .max_tokens(Some(self.max_tokens));
        // Chat Completions, not the Responses route: a local Ollama or vLLM,
        // and the compatible cloud providers, speak that one endpoint.
        let answered = match self.shape {
            Shape::Openai => {
                let model = rig_core::providers::openai::OpenAIConfig::new(
                    self.key.clone().unwrap_or_else(|| "local".into()),
                )
                .with_base_url(&self.base_url)
                .connect(self.wire.clone())
                .chat(&self.model);
                model.call(request).await
            }
            Shape::Anthropic => {
                let model = rig_core::providers::anthropic::AnthropicConfig::new(
                    self.key.clone().unwrap_or_default(),
                )
                .with_base_url(&self.base_url)
                .connect(self.wire.clone())
                .completion(&self.model);
                model.call(request).await
            }
        };
        // A refused call is not a provider failure: the wire never sent it,
        // and the person is told so in the product's own words.
        if let Some(run) = asked.guard.as_ref().filter(|run| run.refused()) {
            let mut refused = AppError::new(guard::REFUSED);
            if let Some(hit) = run.last_hit() {
                refused = refused
                    .with("incident", hit.kind())
                    .with("class", hit.class());
                if let Some(tool) = hit.tool() {
                    refused = refused.with("tool", tool);
                }
                if let Some(source) = hit.source() {
                    refused = refused.with("source", source);
                }
            }
            return Err(refused);
        }
        answered.map_err(|err| {
            // The kind and the status only: rig's message can carry the
            // provider's answer, and that is never logged. The company model's
            // ladder reads the status to know whether the next rung is worth
            // trying.
            let status = err.provider_response_status();
            let kind = match &err {
                ProviderError::Http(_) => "http",
                ProviderError::Provider(_)
                | ProviderError::ProviderResponse(_)
                | ProviderError::InvalidAuthentication(_) => "provider",
                ProviderError::Response(_) => "response",
                _ => "other",
            };
            let mut failed = AppError::new("agents.provider_failed").with("kind", kind);
            if let Some(status) = status {
                failed = failed.with("status", status.as_u16());
            }
            failed
        })
    }
}

impl Provider for RigProvider {
    fn reply<'a>(&'a self, asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async move {
            let answered = self.complete(asked).await?;
            let mut words: Vec<String> = Vec::new();
            let mut calls = Vec::new();
            for content in answered.choice {
                match content {
                    AssistantContent::Text(text) => words.push(text.text),
                    AssistantContent::ToolCall(call) => calls.push(Call {
                        id: call.id.wire().into_owned(),
                        tool: from_the_wire(call.function.name.as_str()),
                        input: call.function.arguments_value(),
                        carried: serde_json::to_value(&call).ok(),
                    }),
                    // A reasoning model's thinking is not an answer: it is
                    // never shown, stored or logged (spec 148).
                    _ => {}
                }
            }
            let words = words.join("\n");
            Ok(Reply {
                words: (!words.trim().is_empty()).then_some(words),
                calls,
                tokens_in: answered.usage.input_tokens.unwrap_or(0),
                tokens_out: answered.usage.output_tokens.unwrap_or(0),
            })
        })
    }
}

/// A picture's type, as rig names it: only those `agents::PICTURES` lists.
fn picture_type(media_type: &str) -> Result<ImageMediaType> {
    match media_type {
        "image/jpeg" => Ok(ImageMediaType::JPEG),
        "image/png" => Ok(ImageMediaType::PNG),
        "image/webp" => Ok(ImageMediaType::WEBP),
        "image/gif" => Ok(ImageMediaType::GIF),
        other => Err(AppError::new("agents.not_a_picture").with("type", other)),
    }
}

/// An action's name as a provider's tool name: `sales.create_quote` is
/// `sales__create_quote`.
pub fn on_the_wire(action: &str) -> String {
    action.replacen('.', "__", 1)
}

/// The same, read back.
pub fn from_the_wire(tool: &str) -> String {
    tool.replacen("__", ".", 1)
}

/// rig's tool call for one of ours: the one the provider sent, when it is
/// kept, or one made from our call (a scripted conversation).
fn rig_call(call: &Call) -> Result<ToolCall> {
    if let Some(carried) = call.carried.clone()
        && let Ok(parsed) = serde_json::from_value::<ToolCall>(carried)
    {
        return Ok(parsed);
    }
    let name = ToolName::new(on_the_wire(&call.tool))
        .map_err(|_| AppError::new("agents.provider_failed"))?;
    Ok(ToolCall::new(
        CallId::from_wire(call.id.clone()),
        ToolFunction::new(name, call.input.clone()),
    ))
}

/// Our conversation as rig's: the history, and the last message apart, which
/// rig sends as the prompt. The answers to one turn's calls go together, in
/// one message, as the providers ask.
fn conversation(asked: &Asked) -> Result<(Vec<Message>, Message)> {
    let mut messages: Vec<Message> = Vec::new();
    let mut answers: Vec<UserContent> = Vec::new();
    let mut calls: Vec<ToolCall> = Vec::new();
    for said in &asked.said {
        if !matches!(said, Said::Tool { .. }) && !answers.is_empty() {
            messages.push(Message::User {
                content: std::mem::take(&mut answers),
            });
        }
        match said {
            Said::Person { words } => messages.push(Message::user(words.clone())),
            // A picture goes as base64 with its type, which both wires take
            // (measured on rig 0.47.2: OpenAI's as a data address, Anthropic's
            // as an image source; raw bytes neither).
            Said::Looking {
                words,
                media_type,
                base64,
                ..
            } => messages.push(Message::User {
                content: vec![
                    UserContent::text(words.clone()),
                    UserContent::image_base64(
                        base64.clone(),
                        Some(picture_type(media_type)?),
                        None,
                    ),
                ],
            }),
            Said::Model {
                words,
                calls: asked_for,
            } => {
                let mut content = Vec::new();
                if let Some(words) = words.as_ref().filter(|words| !words.trim().is_empty()) {
                    content.push(AssistantContent::text(words.clone()));
                }
                for call in asked_for {
                    let call = rig_call(call)?;
                    calls.push(call.clone());
                    content.push(AssistantContent::ToolCall(call));
                }
                messages.push(Message::Assistant(AssistantMessage::new(content)));
            }
            Said::Tool { call, told } => {
                let answered = calls
                    .iter()
                    .find(|asked| asked.id.wire().as_ref() == call)
                    .ok_or_else(|| AppError::internal("agents.answer_to_no_call"))?;
                answers.push(UserContent::tool_result(
                    answered.id.clone(),
                    answered.function.name.clone(),
                    vec![ToolResultContent::text(told.to_string())],
                ));
            }
        }
    }
    if !answers.is_empty() {
        messages.push(Message::User { content: answers });
    }
    let prompt = messages
        .pop()
        .ok_or_else(|| AppError::internal("agents.nothing_to_send"))?;
    Ok((messages, prompt))
}
