//! One model step. Neither transport runs a workspace or external action.
//! Only Parchment receives and dispatches validated tool proposals.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use url::{Host, Url};
use zeroize::Zeroizing;

mod chatgpt;
mod completions;
mod sse;
pub(super) use chatgpt::{account, check_connection, login, logout, models};
#[cfg(test)]
mod tests;

const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Clone, Default)]
pub(super) struct Config {
    pub chatgpt: bool,
    pub endpoint: String,
    pub model: String,
    pub key: Zeroizing<String>,
    // One worker owns the whole turn, including compaction and tool calls.
    pub(super) resolved: std::sync::OnceLock<String>,
    pub(super) limit: Cell<Option<usize>>,
    pub(super) tokens: Cell<Option<(usize, usize)>>,
}

impl Config {
    pub(super) fn prepare(&self, cancel: &AtomicBool) -> Result<()> {
        check(cancel)?;
        if self.chatgpt && self.resolved.get().is_none() {
            chatgpt::prepare(self, cancel)?;
        }
        Ok(())
    }

    pub(super) fn context_limit(&self) -> Option<usize> {
        self.limit.get()
    }

    pub(super) fn usage(&self) -> Option<(usize, usize)> {
        self.tokens.get()
    }

    fn observe(&self, metadata: &Value) {
        if let Some(limit) = context_length(metadata) {
            self.limit.set(Some(limit));
        }
        let usage = &metadata["usage"];
        if let Some(input) = count(usage, &["input_tokens", "prompt_tokens"]) {
            let output = count(usage, &["output_tokens", "completion_tokens"]).unwrap_or_default();
            self.tokens.set(Some((input, output)));
        }
    }
}

fn count(value: &Value, names: &[&str]) -> Option<usize> {
    names
        .iter()
        .find_map(|key| value[*key].as_u64()?.try_into().ok())
}

fn context_length(value: &Value) -> Option<usize> {
    count(
        value,
        &[
            "context_window",
            "context_length",
            "max_context_length",
            "max_input_tokens",
        ],
    )
    .filter(|&n| n > 0)
}

#[derive(Debug)]
struct ContextOverflow;

impl std::fmt::Display for ContextOverflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The request exceeds the model’s context window.")
    }
}

impl std::error::Error for ContextOverflow {}

pub(super) fn context_overflow(error: &anyhow::Error) -> bool {
    error.is::<ContextOverflow>()
}

// Provider errors can echo prompts or credentials. Classify them locally,
// and only expose our own messages to the UI and transcript.
fn is_overflow(error: &Value) -> bool {
    let message = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        error["code"].as_str().or_else(|| error["type"].as_str()),
        Some(
            "context_length_exceeded"
                | "context_window_exceeded"
                | "input_too_long"
                | "exceed_context_size"
        )
    ) || message.contains("maximum context length")
        || message.contains("context length exceeded")
        || message.contains("exceeds the context window")
        || message.contains("exceeds the available context size")
}

#[derive(Debug, PartialEq)]
pub(super) enum Reply {
    Text(String),
    Call { name: String, arguments: Value },
}

pub(super) fn complete(
    config: &Config,
    messages: &[Value],
    tools: &[Value],
    cancel: &AtomicBool,
) -> Result<Reply> {
    stream(config, messages, tools, cancel, &mut |_| {})
}

pub(super) fn stream(
    config: &Config,
    messages: &[Value],
    tools: &[Value],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<Reply> {
    config.tokens.set(None);
    config.prepare(cancel)?;
    let reply = if config.chatgpt {
        chatgpt::complete(config, messages, tools, cancel, on_delta)?
    } else {
        compatible(config, messages, tools, cancel, on_delta)?
    };
    check(cancel)?;
    Ok(reply)
}

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "AI request cancelled.");
    Ok(())
}

fn text(value: &Value) -> Result<Reply> {
    let answer = value.as_str().unwrap_or_default().trim();
    ensure!(!answer.is_empty(), "The model returned an empty answer.");
    ensure!(answer.len() <= MAX_OUTPUT, "The answer is too long.");
    Ok(Reply::Text(answer.to_owned()))
}

fn call(name: &Value, arguments: &Value, tools: &[Value]) -> Result<Reply> {
    let name = name.as_str().context("Missing tool name.")?;
    ensure!(
        tools.iter().any(|tool| tool["name"] == name),
        "The model requested an unavailable action."
    );
    let arguments = match arguments {
        Value::String(s) => serde_json::from_str(s).context("Invalid tool arguments.")?,
        value => value.clone(),
    };
    ensure!(
        arguments.is_object(),
        "The model’s tool arguments must be an object."
    );
    Ok(Reply::Call {
        name: name.to_owned(),
        arguments,
    })
}

fn endpoint(input: &str, has_key: bool) -> Result<Url> {
    let mut url =
        Url::parse(input.trim()).context("Enter the server URL including https:// or http://.")?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
            && url.host().is_some(),
        "Enter a base URL without credentials, query, or fragment."
    );
    let local = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback() || (!has_key && ip.is_private()),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || (!has_key && ip.is_unique_local()),
        _ => false,
    };
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && local),
        "Use HTTPS. HTTP is allowed on localhost or a private IP without an API key."
    );
    let base = url.path().trim_end_matches('/');
    let path = if base.ends_with("/chat/completions") {
        base.to_owned()
    } else if base.is_empty() {
        "/v1/chat/completions".to_owned()
    } else {
        format!("{base}/chat/completions")
    };
    url.set_path(&path);
    Ok(url)
}

// Both transports keep the original cap on instructions, text, tool
// declarations and metadata. Only bounded inline image data gets extra room.
fn payload(body: &Value, messages: &[Value]) -> Result<Vec<u8>> {
    use super::context::{MAX_IMAGE_URL, MAX_IMAGES};
    let mut image_bytes = 0;
    let mut count = 0;
    for part in messages
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
    {
        if part["type"] == "image_url" {
            let url = part["image_url"]["url"]
                .as_str()
                .context("Missing image data.")?;
            count += 1;
            ensure!(
                count <= MAX_IMAGES
                    && url.len() <= MAX_IMAGE_URL
                    && (url.starts_with("data:image/png;base64,")
                        || url.starts_with("data:image/jpeg;base64,")),
                "Check the number, size and format of your attached images."
            );
            image_bytes += url.len();
        }
    }
    let bytes = serde_json::to_vec(body)?;
    ensure!(
        bytes.len() <= MAX_INPUT + image_bytes,
        "This request is too large. Shorten the conversation or source."
    );
    Ok(bytes)
}

fn compatible(
    config: &Config,
    messages: &[Value],
    tools: &[Value],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<Reply> {
    let key = config.key.trim();
    let url = endpoint(&config.endpoint, !key.is_empty())?;
    let model = config.model.trim();
    ensure!(!model.is_empty(), "Choose a model in AI settings.");
    let mut body = json!({"model":model,"messages":messages,"stream":true,"stream_options":{"include_usage":true}});
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.iter().map(|t| json!({
            "type":"function",
            "function":{"name": t["name"], "description":t["description"], "parameters":t["inputSchema"]}
        })).collect());
        body["parallel_tool_calls"] = false.into();
    }
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(12)))
            .timeout_global(Some(TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build(),
    );
    loop {
        let mut request = agent
            .post(url.as_str())
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream, application/json");
        if !key.is_empty() {
            let mut auth = ureq::http::HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| anyhow::anyhow!("Invalid API key format."))?;
            auth.set_sensitive(true);
            request = request.header("Authorization", auth);
        }
        let data = payload(&body, messages)?;
        check(cancel)?;
        // Servers and HTTP libraries may echo input or credentials on errors.
        let mut response = request.send(data.as_slice()).map_err(|_| {
            anyhow::anyhow!(
                "Could not reach the AI server. Check the URL, TLS certificate and connection."
            )
        })?;
        check(cancel)?;
        let status = response.status();
        if !status.is_success() {
            if matches!(status.as_u16(), 400 | 413 | 422) {
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(128 * 1024)
                    .read_to_vec()
                    .unwrap_or_default();
                let value = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
                let error = value.get("error").unwrap_or(&value);
                if is_overflow(error) {
                    return Err(ContextOverflow.into());
                }
                // Retry only explicit capability rejections, before any response
                // has streamed. Never reissue a partial or interrupted turn.
                let details = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                if details.contains("stream_options")
                    && body
                        .as_object_mut()
                        .unwrap()
                        .remove("stream_options")
                        .is_some()
                {
                    continue;
                }
                if body["stream"] == true
                    && details.contains("stream")
                    && !details.contains("stream_options")
                    && [
                        "not supported",
                        "unsupported",
                        "does not support",
                        "disabled",
                        "must be false",
                    ]
                    .iter()
                    .any(|s| details.contains(s))
                {
                    body["stream"] = false.into();
                    body.as_object_mut().unwrap().remove("stream_options");
                    continue;
                }
            }
            let reason = match status.as_u16() {
                300..400 => "Redirect refused. Enter the final endpoint URL.",
                401 | 403 => "Check the server’s API key and model access.",
                404 => "Check the server URL and model name.",
                429 => "Rate limit reached. Try again later.",
                400 | 413 | 422 if messages.iter().any(|m| m["content"].is_array()) => {
                    "Check that the model accepts images and that the attachments fit its limits."
                }
                400 | 422 if !tools.is_empty() => "Check the model and its support for tool calls.",
                _ => "The AI server rejected the request.",
            };
            bail!("HTTP {}. {reason}", status.as_u16());
        }
        return completions::read(
            response.into_body().into_reader(),
            config,
            tools,
            cancel,
            on_delta,
        );
    }
}
