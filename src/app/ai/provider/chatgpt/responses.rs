//! ChatGPT plan usage is scoped to the public API. Never send OAuth
//! credentials to an endpoint configured for the compatible provider.
use super::*;
use std::{
    collections::HashSet,
    io::{BufReader, Read},
};

const NAMESPACE: &str = "parchment";
const USAGE_LIMIT: &str =
    "ChatGPT usage limit reached. Choose Manage usage to check your plan and Parchment limits.";

fn bearer(session: &Session) -> Result<ureq::http::HeaderValue> {
    let mut header = ureq::http::HeaderValue::from_str(&format!("Bearer {}", session.access))
        .map_err(|_| anyhow!(RECONNECT))?;
    header.set_sensitive(true);
    Ok(header)
}

fn failure(status: u16, error: &Value) -> anyhow::Error {
    if is_overflow(error) {
        return ContextOverflow.into();
    }
    let reason = match error["code"].as_str().unwrap_or_default() {
        "subscription_sharing_usage_limit_exceeded" => USAGE_LIMIT,
        "subscription_sharing_user_not_eligible" => {
            "ChatGPT plan usage isn’t available for this account or workspace."
        }
        "subscription_sharing_usage_unavailable" => {
            "Couldn’t check your ChatGPT plan allowance. Try again later."
        }
        "subscription_sharing_unsupported_capability" => {
            "This model or request isn’t supported by ChatGPT plan usage."
        }
        _ if status == 401 || status == 403 => RECONNECT,
        _ if status == 429 => "ChatGPT is rate limited. Check Manage usage or try later.",
        _ => "ChatGPT couldn’t complete this request. Check your model and plan.",
    };
    if status == 200 {
        anyhow!(reason)
    } else {
        anyhow!("{reason} (HTTP {status})")
    }
}

fn checked(mut response: ureq::http::Response<ureq::Body>) -> Result<ureq::Body> {
    let status = response.status();
    if !status.is_success() {
        let data = response
            .body_mut()
            .with_config()
            .limit(128 * 1024)
            .read_to_vec()
            .unwrap_or_default();
        let value = serde_json::from_slice::<Value>(&data).unwrap_or_default();
        return Err(failure(status.as_u16(), &value["error"]));
    }
    Ok(response.into_body())
}

pub(in crate::app::ai) fn models() -> Result<Vec<(String, String)>> {
    Ok(catalog(&session()?)?
        .into_iter()
        .map(|model| (model.id, model.name))
        .collect())
}

struct Model {
    id: String,
    name: String,
    context: Option<usize>,
}

fn catalog(session: &Session) -> Result<Vec<Model>> {
    let response = http(Duration::from_secs(25))
        .get("https://api.openai.com/v1/models")
        .header("Authorization", bearer(session)?)
        .call()
        .map_err(|_| anyhow!("Couldn’t load ChatGPT models. Check your connection."))?;
    let data = checked(response)?
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_vec()?;
    let value: Value = serde_json::from_slice(&data)?;
    parse_catalog(&value)
}

fn parse_catalog(value: &Value) -> Result<Vec<Model>> {
    let choices = value["models"]
        .as_array()
        .context("No ChatGPT model catalog.")?
        .iter()
        .filter(|item| item["visibility"] == "list")
        .filter_map(|item| {
            let id = item["slug"].as_str()?;
            Some(Model {
                id: id.to_owned(),
                name: item["display_name"].as_str().unwrap_or(id).to_owned(),
                context: context_length(item),
            })
        })
        .collect::<Vec<_>>();
    ensure!(
        !choices.is_empty(),
        "No models are available for your ChatGPT plan."
    );
    Ok(choices)
}

pub(in crate::app::ai::provider) fn prepare(config: &Config, cancel: &AtomicBool) -> Result<()> {
    let session = session()?;
    check(cancel)?;
    let models = catalog(&session);
    check(cancel)?;
    resolve(config, models)
}

fn resolve(config: &Config, models: Result<Vec<Model>>) -> Result<()> {
    let selected = config.model.trim();
    let (id, limit) = if selected.is_empty() {
        let first = models?
            .into_iter()
            .next()
            .context("No available ChatGPT models.")?;
        (first.id, first.context)
    } else {
        // A saved explicit model may still work when catalog discovery fails.
        let limit = models.ok().and_then(|models| {
            models
                .into_iter()
                .find(|model| model.id == selected)?
                .context
        });
        (selected.to_owned(), limit)
    };
    config.limit.set(limit);
    let _ = config.resolved.set(id);
    Ok(())
}

fn body(model: &str, messages: &[Value], tools: &[Value]) -> Result<Value> {
    let mut instructions = Vec::new();
    let mut input = Vec::new();
    for msg in messages {
        match msg["role"].as_str() {
            Some("system" | "developer") => {
                instructions.push(msg["content"].as_str().context("Expected instructions.")?);
            }
            Some("tool") => input.push(json!({
                "type": "function_call_output",
                "call_id": msg["tool_call_id"],
                "output": msg["content"]
            })),
            Some("user" | "assistant") => {
                if let Some(parts) = msg["content"].as_array() {
                    ensure!(
                        msg["role"] == "user" && !parts.is_empty(),
                        "Invalid image message."
                    );
                    let mut content = Vec::with_capacity(parts.len());
                    for part in parts {
                        content.push(match part["type"].as_str() {
                            Some("text") => {
                                let text =
                                    part["text"].as_str().context("Missing message text.")?;
                                json!({"type":"input_text","text":text})
                            }
                            Some("image_url") => {
                                let url = part["image_url"]["url"]
                                    .as_str()
                                    .context("Missing image data.")?;
                                json!({"type":"input_image","image_url":url,"detail":"auto"})
                            }
                            _ => bail!("Unsupported user message attachment."),
                        });
                    }
                    let mut message = json!({"type":"message","role":"user"});
                    message["content"] = Value::Array(content);
                    input.push(message);
                } else if let Some(content) = msg["content"].as_str().filter(|s| !s.is_empty()) {
                    input.push(json!({"type": "message", "role": msg["role"], "content": content}));
                }
                if let Some(calls) = msg["tool_calls"].as_array() {
                    for call in calls {
                        let f = &call["function"];
                        input.push(json!({
                            "type": "function_call",
                            "call_id": call["id"],
                            "namespace": NAMESPACE,
                            "name": f["name"],
                            "arguments": f["arguments"]
                        }));
                    }
                }
            }
            _ => bail!("Unknown chat message type."),
        }
    }
    let mut body =
        json!({"model":model,"store":false,"stream":true,"instructions":instructions.join("\n\n")});
    body["input"] = Value::Array(input);
    if !tools.is_empty() {
        let functions = tools
            .iter()
            .map(|item| {
                json!({
                    "type":"function","name":item["name"],"description":item["description"],
                    "parameters":item["inputSchema"],"strict":false
                })
            })
            .collect::<Vec<_>>();
        body["tools"] = json!([{"type":"namespace","name":NAMESPACE,"description":"Actions handled by the local Parchment app.","tools":functions}]);
        body["parallel_tool_calls"] = false.into();
    }
    Ok(body)
}

pub(in crate::app::ai::provider) fn complete(
    config: &Config,
    messages: &[Value],
    tools: &[Value],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<Reply> {
    let session = session()?;
    check(cancel)?;
    let model = config.resolved.get().context("Select a ChatGPT model.")?;
    let payload = payload(&body(model, messages, tools)?, messages)?;
    check(cancel)?;
    let response = http(TIMEOUT)
        .post("https://api.openai.com/v1/responses")
        .header("Authorization", bearer(&session)?)
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .send(payload.as_slice())
        .map_err(|_| anyhow!("Couldn’t reach ChatGPT. Check your connection."))?;
    read(
        checked(response)?.into_reader(),
        config,
        tools,
        cancel,
        on_delta,
    )
}

// Deltas, including function arguments, are never executable. The successful
// terminal event is authoritative and an interrupted stream is an error.
fn read(
    reader: impl Read,
    config: &Config,
    tools: &[Value],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<Reply> {
    let mut written = 0;
    let mut hidden = HashSet::new();
    let mut finished = Vec::new();
    let mut events = sse::Events::new(BufReader::new(reader));
    while let Some(mut event) = events.next(cancel)? {
        let idx = event["output_index"].as_u64().unwrap_or_default();
        match event["type"].as_str() {
            Some("response.output_item.added") => {
                if !visible_message(&event["item"]) {
                    hidden.insert(idx);
                }
            }
            Some("response.output_text.delta" | "response.refusal.delta")
                if !hidden.contains(&idx) =>
            {
                if let Some(delta) = event["delta"].as_str().filter(|s| !s.is_empty()) {
                    written += delta.len();
                    ensure!(written <= MAX_OUTPUT, "The answer is too long.");
                    on_delta(delta);
                }
            }
            Some("response.output_item.done") => finished.push(event["item"].take()),
            Some("response.completed") => {
                let response = &event["response"];
                config.observe(response);
                ensure!(
                    response["status"].is_null() || response["status"] == "completed",
                    "ChatGPT did not finish this response."
                );
                // Some streams provide completed items separately and
                // omit the repeated payload from the terminal event.
                let items = response["output"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&finished);
                return answer(items, tools);
            }
            Some("response.incomplete") => bail!("ChatGPT returned an incomplete answer."),
            Some("response.failed") => return Err(failure(200, &event["response"]["error"])),
            Some("error") => return Err(failure(200, &event)),
            _ => {}
        }
    }
    bail!("The ChatGPT stream ended before completion. Try again.")
}

fn visible_message(item: &Value) -> bool {
    item["type"] == "message"
        && !matches!(
            item["phase"].as_str(),
            Some("commentary" | "partial_answer")
        )
}

fn answer(items: &[Value], tools: &[Value]) -> Result<Reply> {
    let mut result = None;
    let mut message = String::new();
    for item in items {
        if item["type"] == "function_call" {
            ensure!(result.is_none(), "Ask for one action at a time.");
            ensure!(
                item["namespace"].is_null() || item["namespace"] == NAMESPACE,
                "Unknown action namespace."
            );
            result = Some(call(&item["name"], &item["arguments"], tools)?);
        } else if visible_message(item) {
            for chunk in item["content"].as_array().into_iter().flatten() {
                if let Some(text) = chunk["text"].as_str().or_else(|| chunk["refusal"].as_str()) {
                    message.push_str(text);
                }
            }
        }
    }
    match result {
        Some(reply) => Ok(reply),
        None => text(&Value::String(message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_and_automatic_models_use_their_own_limits() -> Result<()> {
        let list = json!({"models":[
            {"slug":"invisible","visibility":"hide","context_window":500},
            {"slug":"quick","visibility":"list","context_window":8000},
            {"slug":"large","visibility":"list","context_window":128000}]});
        for (selected, id, limit) in [("", "quick", 8000), ("large", "large", 128000)] {
            let config = Config {
                model: selected.into(),
                ..Default::default()
            };
            resolve(&config, parse_catalog(&list))?;
            assert_eq!(config.resolved.get().unwrap(), id);
            assert_eq!(config.context_limit(), Some(limit));
        }
        let config = Config {
            model: "saved".into(),
            ..Default::default()
        };
        resolve(&config, Err(anyhow!("Unavailable")))?;
        assert_eq!(config.resolved.get().unwrap(), "saved");
        assert_eq!(config.context_limit(), None);
        Ok(())
    }

    #[test]
    fn only_visible_text_streams_and_final_response_controls_the_answer() -> Result<()> {
        let events = [
            json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","phase":"commentary"}}),
            json!({"type":"response.output_text.delta","output_index":0,"delta":"hidden"}),
            json!({"type":"response.function_call_arguments.delta","delta":"{}"}),
            json!({"type":"response.output_text.delta","output_index":1,"delta":"Résumé"}),
            json!({"type":"response.output_text.delta","output_index":1,"delta":"!"}),
            json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":51,"output_tokens":7},
                "output":[{"type":"message","content":[{"type":"output_text","text":"Résumé!"}]}]}}),
        ];
        let data = events
            .iter()
            .map(|v| format!("data: {v}\n\n"))
            .collect::<String>();
        let config = Config::default();
        let mut received = vec![];
        let result = read(
            data.as_bytes(),
            &config,
            &[],
            &AtomicBool::new(false),
            &mut |s| received.push(s.to_owned()),
        )?;
        assert_eq!(result, Reply::Text("Résumé!".into()));
        assert_eq!(received, ["Résumé", "!"]);
        assert_eq!(config.usage(), Some((51, 7)));
        assert!(context_overflow(&failure(
            400,
            &json!({"code":"context_length_exceeded"})
        )));
        Ok(())
    }

    #[test]
    fn plan_request_translates_mixed_and_image_only_messages_in_order() -> Result<()> {
        let url = "data:image/png;base64,AA==";
        let image = json!({"type":"image_url","image_url":{"url":url}});
        let messages = [
            json!({"role":"user","content":[{"type":"text","text":"Explain"},image]}),
            json!({"role":"assistant","content":"First image"}),
            json!({"role":"user","content":[image]}),
        ];
        let request = body("model", &messages, &[])?;
        let photo = json!({"type":"input_image","image_url":url,"detail":"auto"});
        assert_eq!(
            request["input"][0]["content"],
            json!([{"type":"input_text","text":"Explain"},photo])
        );
        assert_eq!(request["input"][1]["content"], "First image");
        assert_eq!(request["input"][2]["content"], json!([photo]));
        assert!(
            body(
                "model",
                &[json!({"role":"user","content":[{"type":"image_url"}]})],
                &[]
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn plan_request_preserves_tool_context_without_enabling_hosted_tools() -> Result<()> {
        let request = body(
            "model",
            &[
                json!({"role":"system","content":"Be precise."}),
                json!({"role":"user","content":"Find notes"}),
                json!({"role":"assistant","content":null,"tool_calls":[{"id":"id-1","function":{"name":"search","arguments":"{}"}}]}),
                json!({"role":"tool","tool_call_id":"id-1","content":"result"}),
            ],
            &[json!({"name":"search","description":"Notes","inputSchema":{"type":"object"}})],
        )?;
        assert_eq!(request["store"], false);
        assert_eq!(request["stream"], true);
        assert_eq!(request["instructions"], "Be precise.");
        assert_eq!(request["input"][0]["role"], "user");
        assert_eq!(request["input"][1]["namespace"], NAMESPACE);
        assert_eq!(request["input"][2]["type"], "function_call_output");
        assert_eq!(request["input"][2]["call_id"], "id-1");
        assert_eq!(request["tools"][0]["type"], "namespace");
        assert_eq!(request["tools"][0]["tools"][0]["type"], "function");
        assert_eq!(request["parallel_tool_calls"], false);
        assert!(body("model", &[], &[])?.get("tools").is_none());
        Ok(())
    }

    #[test]
    fn response_requires_terminal_success_and_no_hidden_tool_calls() -> Result<()> {
        let tools = [json!({"name":"search"})];
        let send = |event: Value| {
            let stream_data = format!(
                "event: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}}\n\ndata: {event}\n\n"
            );
            read(
                stream_data.as_bytes(),
                &Config::default(),
                &tools,
                &AtomicBool::new(false),
                &mut |_| {},
            )
        };
        let completed =
            |output| send(json!({"type":"response.completed","response":{"output":output}}));
        assert_eq!(
            completed(
                json!([{"type":"message","content":[{"type":"output_text","text":"Finished"}]}])
            )?,
            Reply::Text("Finished".into())
        );
        let action =
            json!({"type":"function_call","name":"search","namespace":NAMESPACE,"arguments":"{}"});
        assert_eq!(
            completed(json!([action]))?,
            Reply::Call {
                name: "search".into(),
                arguments: json!({})
            }
        );
        assert!(completed(json!([action, action])).is_err());
        assert!(
            completed(json!([{"type":"function_call","name":"bash","arguments":"{}"}])).is_err()
        );
        for event in ["response.incomplete", "error", "response.output_item.done"] {
            assert!(send(json!({"type":event,"item":action})).is_err());
        }
        let limit=send(json!({"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}})).unwrap_err();
        assert!(limit.to_string().contains("Manage usage"));
        Ok(())
    }
}
