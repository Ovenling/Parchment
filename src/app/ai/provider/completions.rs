//! OpenAI-compatible Chat Completions. Forward only visible text. Tool-call
//! fragments stay here until a complete, successful response is validated.
use super::*;
use std::io::{BufRead, BufReader, Read};

const SINGLE_CALL: &str = "Ask the model to request one action at a time.";
const INTERRUPTED: &str = "The AI stream ended before completion. Try again.";

fn validate(value: &Value, config: &Config) -> Result<()> {
    if let Some(error) = value.get("error").filter(|v| !v.is_null()) {
        if is_overflow(error) {
            return Err(ContextOverflow.into());
        }
        bail!("The AI server reported an error.");
    }
    config.observe(value);
    Ok(())
}

fn reason(value: &Value) -> Result<Option<&str>> {
    match value.as_str() {
        Some("length") => bail!("The model stopped at its output limit. Try a shorter request."),
        Some("stop" | "tool_calls") | None => Ok(value.as_str()),
        _ => bail!("The server did not finish the response successfully."),
    }
}

fn json_response(
    reader: impl Read,
    config: &Config,
    tools: &[Value],
    cancel: &AtomicBool,
) -> Result<Reply> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_OUTPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .context("Couldn’t read the AI response.")?;
    check(cancel)?;
    ensure!(bytes.len() <= MAX_OUTPUT, "The AI response exceeds 2 MiB.");
    let value: Value =
        serde_json::from_slice(&bytes).context("Expected a JSON chat completion.")?;
    validate(&value, config)?;
    let choice = &value["choices"][0];
    let finish = reason(&choice["finish_reason"])?;
    let message = &choice["message"];
    if !message["tool_calls"].is_null() {
        let calls = message["tool_calls"]
            .as_array()
            .context("Invalid tool call format.")?;
        ensure!(calls.len() <= 1, SINGLE_CALL);
        if let Some(first) = calls.first() {
            let f = &first["function"];
            return call(&f["name"], &f["arguments"], tools);
        }
    }
    ensure!(finish != Some("tool_calls"), "Incomplete tool call.");
    text(&message["content"])
}

#[derive(Default)]
struct Tool {
    id: Option<String>,
    name: String,
    args: String,
}

impl Tool {
    fn append(&mut self, part: &Value) -> Result<()> {
        ensure!(part["index"].is_null() || part["index"] == 0, SINGLE_CALL);
        ensure!(
            part["type"].is_null() || part["type"] == "function",
            "Unsupported tool type."
        );
        if let Some(id) = part["id"].as_str().filter(|id| !id.is_empty()) {
            ensure!(
                self.id.as_deref().is_none_or(|previous| previous == id),
                SINGLE_CALL
            );
            self.id = Some(id.into());
        }
        let f = &part["function"];
        if let Some(name) = f["name"].as_str() {
            self.name.push_str(name);
        }
        if let Some(args) = f.get("arguments").filter(|v| !v.is_null()) {
            match args {
                Value::String(s) => self.args.push_str(s),
                Value::Object(_) if self.args.is_empty() => self.args = args.to_string(),
                _ => bail!("Invalid tool arguments."),
            }
        }
        ensure!(
            self.name.len() + self.args.len() <= MAX_OUTPUT,
            "Tool call is too large."
        );
        Ok(())
    }
}

pub(super) fn read(
    reader: impl Read,
    config: &Config,
    tools: &[Value],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<Reply> {
    let mut reader = BufReader::new(reader);
    // Some local servers always return JSON, even for stream=true. Inspect
    // only the first non-space byte so a server needn't set a MIME type.
    loop {
        check(cancel)?;
        let prefix = reader
            .fill_buf()
            .context("Couldn’t read the AI response.")?;
        let Some(first) = prefix.first() else {
            bail!(INTERRUPTED)
        };
        if *first == b'{' {
            return json_response(reader, config, tools, cancel);
        }
        if !first.is_ascii_whitespace() {
            break;
        }
        let n = prefix
            .iter()
            .take_while(|b| b.is_ascii_whitespace())
            .count();
        reader.consume(n);
    }

    let mut events = sse::Events::new(reader);
    let mut content = String::new();
    let mut pending: Option<Tool> = None;
    let mut finish = None;
    while let Some(chunk) = events.next(cancel)? {
        validate(&chunk, config)?;
        let Some(choice) = chunk["choices"].as_array().and_then(|items| items.first()) else {
            // A final usage-only chunk has no choices.
            continue;
        };
        ensure!(finish.is_none(), "Unexpected output after completion.");
        ensure!(
            choice["index"].is_null() || choice["index"] == 0,
            "Unexpected completion choice."
        );
        let delta = &choice["delta"];
        if let Some(part) = delta["content"]
            .as_str()
            .or_else(|| delta["refusal"].as_str())
            .filter(|s| !s.is_empty())
        {
            ensure!(
                content.len() + part.len() <= MAX_OUTPUT,
                "The answer is too long."
            );
            content.push_str(part);
            on_delta(part);
        }
        if !delta["tool_calls"].is_null() {
            let parts = delta["tool_calls"]
                .as_array()
                .context("Invalid tool call format.")?;
            ensure!(parts.len() <= 1, SINGLE_CALL);
            if let Some(part) = parts.first() {
                pending.get_or_insert_default().append(part)?;
            }
        }
        finish = reason(&choice["finish_reason"])?.map(str::to_owned);
    }
    check(cancel)?;
    if let Some(tool) = pending {
        ensure!(finish.is_some(), "Incomplete tool call.");
        return call(&Value::String(tool.name), &Value::String(tool.args), tools);
    }
    ensure!(
        finish.as_deref() != Some("tool_calls"),
        "Incomplete tool call."
    );
    ensure!(events.done || finish.is_some(), INTERRUPTED);
    text(&Value::String(content))
}
