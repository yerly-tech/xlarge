//! Anthropic Messages through the same guarded, buffered wire as Chat Completions.

use anthropic::Client;
use anthropic::transport::{AttemptOptions, Body, HttpClient, TransportError};
use anthropic::types::messages::{
    Base64ImageSourceMediaType, ContentBlock, ContentBlockParam as Block, ImageBlockParamSource,
    MessageCreateParams, MessageParam, Tool, ToolInputSchema, ToolUseBlockParam,
};

use super::{Asked, Call, Reply, RigProvider, Said, Wire, from_the_wire, on_the_wire};
use crate::error::{AppError, Result};

impl HttpClient for Wire {
    async fn send(
        &self,
        request: http::Request<Body>,
        _: AttemptOptions,
    ) -> std::result::Result<http::Response<Body>, TransportError> {
        let (parts, body) = request.into_parts();
        let bytes = body
            .try_into_bytes()
            .map_err(|_| TransportError::other("agents.not_supported"))?;
        let answer = self
            .send_request(parts, bytes)
            .await
            .map_err(|err| TransportError::other(err.code))?;
        let status = http::StatusCode::from_u16(answer.status).map_err(TransportError::other)?;
        // A refusal may quote the request. Discard it before the SDK sees it.
        let body = if status.is_success() {
            answer.body
        } else {
            Vec::new()
        };
        http::Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Body::from(body))
            .map_err(TransportError::other)
    }
}

impl RigProvider {
    pub(super) async fn anthropic(&self, asked: &Asked) -> Result<Reply> {
        // Wire owns the deadline and the destination. Never retry a model call.
        let builder = Client::builder()
            .base_url(&self.base_url)
            // Keep the Messages contract used by existing gateways (ADR 0033).
            .default_header("anthropic-version", "2023-06-01")
            .http_client(self.wire.clone())
            .max_retries(0)
            .max_redirects(0)
            .timeout(None);
        let client = match &self.key {
            Some(key) => builder.default_header("x-api-key", key.as_str()),
            None => builder.without_auth(),
        }
        .build()
        .map_err(|_| AppError::new("agents.provider_failed"))?;

        let max_tokens =
            i64::try_from(self.max_tokens).map_err(|_| AppError::new("agents.provider_failed"))?;
        let mut params = MessageCreateParams::new(&self.model, messages(asked)?, max_tokens)
            .system(asked.preamble());
        for tool in &asked.tools {
            params = params.add_tool(
                Tool::new(
                    on_the_wire(&tool.name),
                    ToolInputSchema::from_raw(tool.input.clone()),
                )
                .description(tool.summary.clone()),
            );
        }
        let message = client.messages().create(params).await.map_err(|err| {
            let kind = match &err {
                anthropic::CallError::Decode(_) => "response",
                anthropic::CallError::Api(_) => "provider",
                _ => "http",
            };
            let mut failed = AppError::new("agents.provider_failed").with("kind", kind);
            if let Some(status) = err.status() {
                failed = failed.with("status", status.as_u16());
            }
            failed
        })?;
        let mut words = Vec::new();
        let mut calls = Vec::new();
        for block in message.content {
            match block {
                ContentBlock::Text(text) => words.push(text.text),
                ContentBlock::ToolUse(call) => calls.push(Call {
                    id: call.id,
                    tool: from_the_wire(&call.name),
                    input: call.input,
                    carried: None,
                }),
                // Thinking is never shown, stored or logged.
                _ => {}
            }
        }
        let words = words.join("\n");
        // Keep rig's accounting: Anthropic reports cache reads and writes separately.
        let usage = message.usage;
        let tokens_in = [
            usage.input_tokens,
            usage.cache_read_input_tokens.unwrap_or_default(),
            usage.cache_creation_input_tokens.unwrap_or_default(),
        ]
        .into_iter()
        .try_fold(0_u64, |sum, count| sum.checked_add(count.try_into().ok()?))
        .ok_or_else(|| AppError::new("agents.provider_failed"))?;
        Ok(Reply {
            words: (!words.trim().is_empty()).then_some(words),
            calls,
            tokens_in,
            tokens_out: usage
                .output_tokens
                .try_into()
                .map_err(|_| AppError::new("agents.provider_failed"))?,
        })
    }
}

fn messages(asked: &Asked) -> Result<Vec<MessageParam>> {
    let mut messages = Vec::new();
    let mut calls = Vec::new();
    let mut answers: Vec<Block> = Vec::new();
    for said in &asked.said {
        // All results of a single assistant turn belong in one user message.
        if !matches!(said, Said::Tool { .. }) && !answers.is_empty() {
            messages.push(MessageParam::user(std::mem::take(&mut answers)));
        }
        match said {
            Said::Person { words } => messages.push(MessageParam::user(words.clone())),
            Said::Looking { words, picture } => {
                let media = Base64ImageSourceMediaType::try_from(picture.media_type.as_str())
                    .map_err(|_| {
                        AppError::new("agents.not_a_picture").with("type", &picture.media_type)
                    })?;
                messages.push(MessageParam::user(vec![
                    Block::text(words),
                    Block::image(ImageBlockParamSource::base64(&picture.base64, media)),
                ]));
            }
            Said::Model {
                words,
                calls: requested,
            } => {
                let mut blocks = Vec::new();
                if let Some(words) = words.as_ref().filter(|s| !s.trim().is_empty()) {
                    blocks.push(Block::text(words));
                }
                for call in requested {
                    calls.push(&call.id);
                    blocks.push(Block::ToolUse(
                        ToolUseBlockParam::builder()
                            .id(&call.id)
                            .name(on_the_wire(&call.tool))
                            .input(call.input.clone())
                            .build(),
                    ));
                }
                messages.push(MessageParam::assistant(blocks));
            }
            Said::Tool { call, told } => {
                if !calls.contains(&call) {
                    return Err(AppError::internal("agents.answer_to_no_call"));
                }
                answers.push(Block::tool_result(call, told.to_string()));
            }
        }
    }
    if !answers.is_empty() {
        messages.push(MessageParam::user(answers));
    }
    if messages.is_empty() {
        return Err(AppError::internal("agents.nothing_to_send"));
    }
    Ok(messages)
}
