use crate::models::canvas::{AvailableModel, ModelPricing};
use crate::services::utf8_chunk::Utf8ChunkBuffer;
use anyhow::{Context, Result};
use futures::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const OPENROUTER_API_URL: &str = "https://openrouter.ai/api/v1";

/// Room for thinking, on top of the answer's own limit.
const THINKING_TOKENS: u32 = 4000;

/// Long enough for a slow model to fill `THINKING_TOKENS`.
const CHAT_TIMEOUT: Duration = Duration::from_secs(120);

/// Service for interacting with OpenRouter API
#[derive(Debug, Clone)]
pub struct OpenRouterService {
    client: Client,
    base_url: String,
    api_key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StreamUpdate {
    pub content: String,
    pub cost_usd: Option<f64>,
}

/// A finished non-streaming answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatCompletion {
    pub content: String,
    /// The effort OpenRouter accepted. `None` when no reasoning field was sent.
    pub reasoning_effort: Option<String>,
}

/// Inputs for one OpenRouter chat completion.
///
/// `chat` does not send a session id. `chat_stream` takes that separately so
/// non-streaming requests keep the same JSON body.
pub struct OpenRouterChatRequest<'a> {
    pub model: &'a str,
    pub messages: Vec<ChatMessage>,
    pub system_prompt: Option<&'a str>,
    pub temperature: Option<f64>,
    /// Limit for the answer. `chat` adds room for thinking, unless it is off.
    pub max_tokens: Option<u32>,
    pub reasoning_effort: Option<&'a str>,
    pub web_search: bool,
    pub web_search_max_results: u32,
}

impl OpenRouterService {
    pub fn new(api_key: String) -> Self {
        Self {
            client: Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| Client::new()),
            base_url: OPENROUTER_API_URL.to_string(),
            api_key,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_base_url(base_url: String) -> Self {
        Self {
            base_url,
            ..Self::new("key".to_string())
        }
    }

    /// Update the API key (called when user updates settings)
    pub fn set_api_key(&mut self, api_key: String) {
        self.api_key = api_key;
    }

    /// Check if the service is configured
    pub fn is_configured(&self) -> bool {
        !self.api_key.is_empty()
    }

    /// Get list of available models
    pub async fn get_available_models(&self) -> Result<Vec<AvailableModel>> {
        if !self.is_configured() {
            return Ok(get_default_models());
        }

        let response = self
            .client
            .get(format!("{}/models", self.base_url))
            .header("Authorization", format!("Bearer {}", self.api_key))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .context("Failed to fetch models")?;

        if !response.status().is_success() {
            return Ok(get_default_models());
        }

        let models_response: ModelsResponse = response
            .json()
            .await
            .context("Failed to parse models response")?;

        let models = models_response
            .data
            .into_iter()
            .map(|m| AvailableModel {
                id: m.id.clone(),
                name: m.name.unwrap_or(m.id.clone()),
                provider: extract_provider(&m.id),
                description: m.description,
                context_length: m.context_length,
                pricing: m.pricing.map(|p| ModelPricing {
                    prompt: p.prompt.parse().unwrap_or(0.0),
                    completion: p.completion.parse().unwrap_or(0.0),
                }),
            })
            .collect();

        Ok(models)
    }

    fn post_chat(&self, body: &ChatRequest) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/chat/completions", self.base_url))
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("HTTP-Referer", "https://grafyn.app")
            .header("X-Title", "Grafyn")
            .json(body)
    }

    /// Send a chat completion request (non-streaming)
    pub async fn chat(&self, request: OpenRouterChatRequest<'_>) -> Result<ChatCompletion> {
        if !self.is_configured() {
            return Err(anyhow::anyhow!("OpenRouter API key not configured"));
        }

        let efforts = match request.reasoning_effort {
            // Models that always think refuse "none", and some take no effort at all.
            Some("none") => vec![Some("none"), Some("low"), None],
            // Some thinking models have no "medium".
            Some("medium") => vec![Some("medium"), Some("high")],
            effort => vec![effort],
        };
        let answer_tokens = request.max_tokens;
        let mut body = build_chat_request(request, false, None);
        let mut refusals: Vec<String> = Vec::new();

        for effort in efforts {
            body.reasoning = build_reasoning(effort, false);
            body.max_tokens = match effort {
                Some("none") => answer_tokens,
                _ => answer_tokens.map(|tokens| tokens + THINKING_TOKENS),
            };
            let response = self
                .post_chat(&body)
                .timeout(CHAT_TIMEOUT)
                .send()
                .await
                .context("Failed to send chat request")?;

            let status = response.status();
            if !status.is_success() {
                let error_text = response.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::BAD_REQUEST {
                    // Any of them can be about the effort only, so all are reported.
                    if !refusals.contains(&error_text) {
                        refusals.push(error_text);
                    }
                    continue;
                }
                return Err(anyhow::anyhow!("OpenRouter API error: {}", error_text));
            }

            let chat_response: ChatResponse = response
                .json()
                .await
                .context("Failed to parse chat response")?;
            let choice = chat_response
                .choices
                .into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("No response from model"))?;
            let content = choice.message.content.unwrap_or_default();
            // An Err, so a sealed prediction is marked failed, not sealed blank or cut off.
            if content.trim().is_empty() {
                return Err(anyhow::anyhow!("Model returned an empty answer"));
            }
            if let Some(reason @ ("length" | "content_filter" | "error")) =
                choice.finish_reason.as_deref()
            {
                return Err(anyhow::anyhow!("Model answer was cut off ({reason})"));
            }
            return Ok(ChatCompletion {
                content,
                reasoning_effort: body.reasoning.map(|reasoning| reasoning.effort),
            });
        }
        Err(anyhow::anyhow!(
            "OpenRouter API error: {}",
            refusals.join("; ")
        ))
    }

    /// Send a streaming chat completion request
    pub async fn chat_stream(
        &self,
        request: OpenRouterChatRequest<'_>,
        session_id: Option<&str>,
    ) -> Result<impl futures::Stream<Item = Result<StreamUpdate>>> {
        if !self.is_configured() {
            return Err(anyhow::anyhow!("OpenRouter API key not configured"));
        }

        let response = self
            .post_chat(&build_chat_request(request, true, session_id))
            .send()
            .await
            .context("Failed to send streaming chat request")?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!("OpenRouter API error: {}", error_text));
        }

        // Buffer raw bytes and split on SSE event boundaries (\n\n) to prevent
        // content loss from TCP chunk splitting. Without this, partial JSON lines
        // silently fail at serde_json::from_str and tokens are dropped.
        //
        // Bytes are decoded via `Utf8ChunkBuffer` rather than
        // `String::from_utf8_lossy` per network chunk: a multibyte UTF-8
        // character split across two TCP chunks would otherwise be replaced
        // with U+FFFD before the continuation bytes ever arrive.
        let byte_stream = Box::pin(response.bytes_stream());

        let stream = futures::stream::unfold(
            (byte_stream, String::new(), Utf8ChunkBuffer::new()),
            |(mut inner, mut buffer, mut utf8_buffer)| async move {
                loop {
                    // Check for complete SSE event in buffer
                    if let Some(pos) = buffer.find("\n\n") {
                        let event = buffer[..pos].to_string();
                        buffer = buffer[pos + 2..].to_string();
                        return Some((parse_sse_chunk(&event), (inner, buffer, utf8_buffer)));
                    }

                    // Need more data from the byte stream
                    match inner.next().await {
                        Some(Ok(bytes)) => {
                            buffer.push_str(&utf8_buffer.push(&bytes));
                        }
                        Some(Err(e)) => {
                            return Some((
                                Err(anyhow::anyhow!("Stream error: {}", e)),
                                (inner, buffer, utf8_buffer),
                            ));
                        }
                        None => {
                            // Stream ended — flush remaining buffer
                            buffer.push_str(&utf8_buffer.flush());
                            if !buffer.trim().is_empty() {
                                let remaining = std::mem::take(&mut buffer);
                                match parse_sse_chunk(&remaining) {
                                    Ok(update) if !update.content.is_empty() || update.cost_usd.is_some() => {
                                        return Some((Ok(update), (inner, buffer, utf8_buffer)));
                                    }
                                    Err(error) => {
                                        return Some((Err(error), (inner, buffer, utf8_buffer)));
                                    }
                                    Ok(_) => {}
                                }
                            }
                            return None;
                        }
                    }
                }
            },
        );

        Ok(stream)
    }
}

fn build_chat_request(
    request: OpenRouterChatRequest<'_>,
    stream: bool,
    session_id: Option<&str>,
) -> ChatRequest {
    let mut messages = Vec::new();
    if let Some(system) = request.system_prompt {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: system.to_string(),
        });
    }
    messages.extend(request.messages);

    ChatRequest {
        model: request.model.to_string(),
        messages,
        stream: Some(stream),
        temperature: request.temperature,
        max_tokens: request.max_tokens,
        reasoning: build_reasoning(request.reasoning_effort, stream),
        plugins: build_web_plugins(request.web_search, request.web_search_max_results),
        session_id: session_id.map(str::to_string),
    }
}

fn build_web_plugins(web_search: bool, web_search_max_results: u32) -> Option<Vec<WebPlugin>> {
    if !web_search {
        return None;
    }

    Some(vec![WebPlugin {
        id: "web".to_string(),
        max_results: Some(web_search_max_results),
    }])
}

fn build_reasoning(reasoning_effort: Option<&str>, stream: bool) -> Option<ReasoningRequest> {
    match reasoning_effort {
        // On visible answers "none" means the model's default, not reasoning off.
        Some("none") if stream => None,
        Some(effort @ ("none" | "minimal" | "low" | "medium" | "high" | "xhigh")) => {
            Some(ReasoningRequest {
                effort: effort.to_string(),
            })
        }
        _ => None,
    }
}

/// Parse SSE chunk to extract content.
///
/// OpenRouter can emit a mid-stream error as a `data:` payload shaped like
/// `{"error": {"message": ..., "code": ...}}`, with or without the normal
/// `choices` beside it. The error is checked first, because a payload with
/// both also parses as an empty `StreamChunk` and the truncated response
/// would count as completed.
fn parse_sse_chunk(chunk: &str) -> Result<StreamUpdate> {
    let mut update = StreamUpdate { content: String::new(), cost_usd: None };

    for line in chunk.lines() {
        if let Some(data) = line.strip_prefix("data: ") {
            if data == "[DONE]" {
                continue;
            }

            if let Ok(error_payload) = serde_json::from_str::<StreamErrorPayload>(data) {
                let message = error_payload
                    .error
                    .message
                    .unwrap_or_else(|| "Unknown streaming error".to_string());
                return Err(anyhow::anyhow!("OpenRouter stream error: {}", message));
            }

            if let Ok(parsed) = serde_json::from_str::<StreamChunk>(data) {
                if let Some(choice) = parsed.choices.first() {
                    if let Some(delta_content) = &choice.delta.content {
                        update.content.push_str(delta_content);
                    }
                }
                if let Some(usage) = parsed.usage {
                    update.cost_usd = usage.cost;
                }
            }
        }
    }

    Ok(update)
}

/// OpenRouter ids are `provider/model`, some with a variant. An Ollama id with a
/// slash starts with a registry host (`hf.co/...`) or ends in a tag (`user/model:8b`).
pub fn is_openrouter_model_id(id: &str) -> bool {
    const VARIANTS: [&str; 8] = [
        "beta", "exacto", "extended", "floor", "free", "nitro", "online", "thinking",
    ];
    id.split_once('/').is_some_and(|(provider, model)| {
        !provider.contains('.')
            && model
                .rsplit_once(':')
                .is_none_or(|(_, variant)| VARIANTS.contains(&variant))
    })
}

/// Extract provider name from model ID (e.g., "openai/gpt-4" -> "Openai")
fn extract_provider(model_id: &str) -> String {
    model_id
        .split('/')
        .next()
        .map(|p| {
            // Capitalize provider name
            let mut chars = p.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => p.to_string(),
            }
        })
        .unwrap_or_else(|| "Unknown".to_string())
}

/// Get default model list when API is not available
fn get_default_models() -> Vec<AvailableModel> {
    vec![
        AvailableModel {
            id: "openai/gpt-4o".to_string(),
            name: "GPT-4o".to_string(),
            provider: "OpenAI".to_string(),
            description: Some("Most capable GPT-4 model".to_string()),
            context_length: Some(128000),
            pricing: None,
        },
        AvailableModel {
            id: "openai/gpt-4o-mini".to_string(),
            name: "GPT-4o Mini".to_string(),
            provider: "OpenAI".to_string(),
            description: Some("Fast and affordable GPT-4".to_string()),
            context_length: Some(128000),
            pricing: None,
        },
        AvailableModel {
            id: "mistralai/mistral-5-flash".to_string(),
            name: "Mistral 5 Flash".to_string(),
            provider: "Mistral".to_string(),
            description: Some("Fast and affordable Mistral model".to_string()),
            context_length: Some(1048576),
            pricing: None,
        },
        AvailableModel {
            id: "anthropic/claude-haiku-4.5".to_string(),
            name: "Claude Haiku 4.5".to_string(),
            provider: "Anthropic".to_string(),
            description: Some("Fast and affordable Claude model".to_string()),
            context_length: Some(200000),
            pricing: None,
        },
        AvailableModel {
            id: "anthropic/claude-opus-5.6".to_string(),
            name: "Claude Opus 5.6".to_string(),
            provider: "Anthropic".to_string(),
            description: Some("Flagship Claude model".to_string()),
            context_length: Some(1000000),
            pricing: None,
        },
        AvailableModel {
            id: "google/gemini-3.8-flash".to_string(),
            name: "Gemini 3.8 Flash".to_string(),
            provider: "Google".to_string(),
            description: Some("Fast Google model".to_string()),
            context_length: Some(1048576),
            pricing: None,
        },
        AvailableModel {
            id: "meta-llama/llama-3.1-70b-instruct".to_string(),
            name: "Llama 3.1 70B".to_string(),
            provider: "Meta".to_string(),
            description: Some("Open source large model".to_string()),
            context_length: Some(131072),
            pricing: None,
        },
    ]
}

// API request/response types

#[derive(Debug, Serialize)]
struct WebPlugin {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_results: Option<u32>,
}

#[derive(Debug, Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugins: Option<Vec<WebPlugin>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct ReasoningRequest {
    effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatAnswer,
    finish_reason: Option<String>,
}

/// `content` is null when a model spends all its tokens on reasoning.
#[derive(Debug, Deserialize)]
struct ChatAnswer {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<StreamUsage>,
}

#[derive(Debug, Deserialize)]
struct StreamUsage {
    #[serde(default)]
    cost: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Debug, Deserialize)]
struct StreamDelta {
    content: Option<String>,
}

/// Shape of a mid-stream SSE error payload, e.g.
/// `{"error": {"message": "rate limited", "code": 429}}`.
#[derive(Debug, Deserialize)]
struct StreamErrorPayload {
    error: StreamErrorDetail,
}

#[derive(Debug, Deserialize)]
struct StreamErrorDetail {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    code: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    data: Vec<ModelInfo>,
}

#[derive(Debug, Deserialize)]
struct ModelInfo {
    id: String,
    name: Option<String>,
    description: Option<String>,
    context_length: Option<u32>,
    pricing: Option<PricingInfo>,
}

#[derive(Debug, Deserialize)]
struct PricingInfo {
    prompt: String,
    completion: String,
}

/// Canned local HTTP server for provider tests.
#[cfg(test)]
pub(crate) mod test_http {
    use std::io::{BufRead, BufReader, Read, Write};

    /// Answer one connection per `(status, body)` reply. Returns the base URL
    /// and a handle that joins to the request bodies received.
    pub(crate) fn serve(
        replies: Vec<(u16, &'static str)>,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in replies {
                let mut stream = BufReader::new(listener.accept().unwrap().0);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut request = vec![0; length];
                stream.read_exact(&mut request).unwrap();
                requests.push(String::from_utf8(request).unwrap());
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            requests
        });
        (url, handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request_with_effort(effort: &str) -> OpenRouterChatRequest<'_> {
        OpenRouterChatRequest {
            model: "openai/gpt-5",
            messages: Vec::new(),
            system_prompt: None,
            temperature: None,
            max_tokens: Some(600),
            reasoning_effort: Some(effort),
            web_search: false,
            web_search_max_results: 0,
        }
    }

    #[test]
    fn effort_none_is_sent_only_by_non_streaming_requests() {
        let hidden =
            serde_json::to_value(build_chat_request(request_with_effort("none"), false, None))
                .unwrap();
        let visible =
            serde_json::to_value(build_chat_request(request_with_effort("none"), true, None))
                .unwrap();

        assert_eq!(hidden["reasoning"]["effort"], "none");
        assert!(visible.get("reasoning").is_none());
    }

    const REFUSED: (u16, &str) = (400, r#"{"error":{"message":"Reasoning is mandatory"}}"#);
    const ANSWER: (u16, &str) = (
        200,
        r#"{"choices":[{"message":{"role":"assistant","content":"answer"}}]}"#,
    );

    /// Runs one `chat`. Returns the accepted effort and the effort and token
    /// limit of every request sent.
    async fn efforts_tried(
        effort: &str,
        replies: Vec<(u16, &'static str)>,
    ) -> (Option<String>, Vec<serde_json::Value>) {
        let (url, server) = test_http::serve(replies);
        let service = OpenRouterService::with_base_url(url);
        let completion = service.chat(request_with_effort(effort)).await.unwrap();
        let sent = server.join().unwrap().into_iter().map(|body| {
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            json!([body["reasoning"]["effort"], body["max_tokens"]])
        });
        (completion.reasoning_effort, sent.collect())
    }

    #[tokio::test]
    async fn a_model_that_always_thinks_gets_low_effort_and_room_to_think() {
        let (effort, sent) = efforts_tried("none", vec![REFUSED, ANSWER]).await;
        assert_eq!(effort.as_deref(), Some("low"));
        assert_eq!(sent, [json!(["none", 600]), json!(["low", 4600])]);

        let (effort, sent) = efforts_tried("none", vec![REFUSED, REFUSED, ANSWER]).await;
        assert_eq!(effort, None);
        assert_eq!(sent[2], json!([null, 4600]));

        let (effort, sent) = efforts_tried("medium", vec![REFUSED, ANSWER]).await;
        assert_eq!(effort.as_deref(), Some("high"));
        assert_eq!(sent, [json!(["medium", 4600]), json!(["high", 4600])]);
    }

    #[tokio::test]
    async fn chat_reports_every_refusal_but_only_a_later_failure_of_another_kind() {
        let bad_model = vec![
            (400, "no such model"),
            (400, "bad effort"),
            (400, "bad effort"),
        ];
        let too_long = vec![
            (400, "reasoning is mandatory"),
            (400, "too long"),
            (400, "too long"),
        ];
        let rate_limited = vec![REFUSED, (429, "rate limited")];
        for (replies, reported) in [
            (bad_model, "no such model; bad effort"),
            (too_long, "reasoning is mandatory; too long"),
            (rate_limited, "rate limited"),
        ] {
            let (url, _server) = test_http::serve(replies);
            let service = OpenRouterService::with_base_url(url);
            let error = service.chat(request_with_effort("none")).await.unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("OpenRouter API error: {reported}")
            );
        }
    }

    #[tokio::test]
    async fn chat_reports_the_effort_it_sent_and_rejects_null_content() {
        let (url, _server) = test_http::serve(vec![
            ANSWER,
            (
                200,
                r#"{"choices":[{"message":{"role":"assistant","content":null}}]}"#,
            ),
        ]);
        let service = OpenRouterService::with_base_url(url);

        let completion = service.chat(request_with_effort("none")).await.unwrap();
        let error = service.chat(request_with_effort("none")).await.unwrap_err();

        assert_eq!(completion.reasoning_effort.as_deref(), Some("none"));
        assert!(error.to_string().contains("empty answer"));
    }

    #[test]
    fn chat_request_serializes_reasoning_effort_without_max_tokens() {
        let request = ChatRequest {
            model: "openai/gpt-5".to_string(),
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: "Think carefully".to_string(),
            }],
            stream: Some(true),
            temperature: Some(0.7),
            max_tokens: None,
            reasoning: Some(ReasoningRequest {
                effort: "high".to_string(),
            }),
            plugins: None,
            session_id: None,
        };

        let value = serde_json::to_value(request).unwrap();

        assert_eq!(value["reasoning"]["effort"], "high");
        assert!(value.get("max_tokens").is_none());
    }

    #[test]
    fn parse_sse_chunk_extracts_content_from_well_formed_delta() {
        let chunk = r#"data: {"choices":[{"delta":{"content":"hello"}}]}"#;
        let result = parse_sse_chunk(chunk).unwrap();
        assert_eq!(result.content, "hello");
    }

    #[test]
    fn parse_sse_chunk_ignores_done_marker() {
        let chunk = "data: [DONE]";
        let result = parse_sse_chunk(chunk).unwrap();
        assert_eq!(result.content, "");
    }

    #[test]
    fn parse_sse_chunk_preserves_usage_cost_from_final_chunk() {
        let chunk = r#"data: {"choices":[],"usage":{"cost":0.002341}}"#;
        let result = parse_sse_chunk(chunk).unwrap();

        assert!(
            format!("{result:?}").contains("cost_usd: Some(0.002341)"),
            "final stream usage must retain OpenRouter's exact response cost"
        );
    }

    #[test]
    fn parse_sse_chunk_surfaces_mid_stream_error_instead_of_dropping_it() {
        let chunk = r#"data: {"error":{"message":"rate limited","code":429}}"#;
        let result = parse_sse_chunk(chunk);
        assert!(
            result.is_err(),
            "mid-stream error payload must surface as Err, not be silently dropped"
        );
        assert!(result.unwrap_err().to_string().contains("rate limited"));
    }

    #[test]
    fn parse_sse_chunk_surfaces_error_that_also_carries_choices() {
        let chunk = r#"data: {"error":{"code":"server_error","message":"Provider disconnected"},"choices":[{"index":0,"delta":{"content":""},"finish_reason":"error"}]}"#;
        let error = parse_sse_chunk(chunk).unwrap_err();
        assert!(error.to_string().contains("Provider disconnected"));
    }

    #[test]
    fn parse_sse_chunk_keeps_content_when_error_is_null() {
        let chunk = r#"data: {"error":null,"choices":[{"delta":{"content":"hello"}}]}"#;
        assert_eq!(parse_sse_chunk(chunk).unwrap().content, "hello");
    }

    #[test]
    fn parse_sse_chunk_surfaces_error_with_missing_message() {
        let chunk = r#"data: {"error":{"code":500}}"#;
        let result = parse_sse_chunk(chunk);
        assert!(result.is_err());
    }
}
