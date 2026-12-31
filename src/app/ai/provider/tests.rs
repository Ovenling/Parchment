use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

#[test]
fn server_url_variants_and_auth_boundaries() {
    for input in [
        "https://host.test",
        "https://host.test/v1/",
        "https://host.test/v1/chat/completions",
    ] {
        assert_eq!(
            endpoint(input, true).unwrap().as_str(),
            "https://host.test/v1/chat/completions"
        );
    }
    assert_eq!(
        endpoint("http://localhost:11434/custom/v1", true)
            .unwrap()
            .as_str(),
        "http://localhost:11434/custom/v1/chat/completions"
    );
    for ip in ["192.168.0.51", "[fd00::1]"] {
        let url = format!("http://{ip}:1234");
        assert!(endpoint(&url, false).is_ok());
        assert!(endpoint(&url, true).is_err());
    }
    for input in [
        "https://example.org?key=a",
        "http://localhost.example",
        "file:///tmp/a",
        "https://user:a@host.test",
    ] {
        assert!(endpoint(input, false).is_err());
    }
}

fn request(response: &str) -> Result<Reply> {
    request_with_content(response, json!("Test"))
}

fn request_with_content(response: &str, content: Value) -> Result<Reply> {
    let expected = content.clone();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}/custom/v1", listener.local_addr()?);
    let response = response.to_owned();
    let server = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("No local model request: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = BufReader::new(&mut stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(request.read_line(&mut head).unwrap() > 0);
        }
        let head = head.to_lowercase();
        assert!(head.starts_with("post /custom/v1/chat/completions "));
        assert!(head.contains("authorization: bearer secret"));
        let len = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mut buf = vec![0; len];
        request.read_exact(&mut buf).unwrap();
        let json: Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(json["stream"], true);
        assert_eq!(json["stream_options"]["include_usage"], true);
        assert_eq!(json["messages"][0]["content"], expected);
        assert_eq!(json["tools"][0]["function"]["name"], "search");
        assert_eq!(json["parallel_tool_calls"], false);
        stream.write_all(response.as_bytes()).unwrap();
    });
    let config = Config {
        endpoint,
        model: "mock".into(),
        key: Zeroizing::new("secret".into()),
        ..Default::default()
    };
    let result = complete(
        &config,
        &[json!({"role":"user","content":content})],
        &[json!({"name":"search","description":"Search","inputSchema":{"type":"object"}})],
        &AtomicBool::new(false),
    );
    server.join().unwrap();
    result
}

#[test]
fn local_endpoint_can_reply_or_propose_only_a_declared_tool() -> Result<()> {
    let completion = |message| {
        let body = json!({"choices":[{"message":message}]}).to_string();
        request(&format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ))
    };
    assert_eq!(
        completion(json!({"content":"OK"}))?,
        Reply::Text("OK".into())
    );
    let calls =
        |name| json!({"tool_calls":[{"function":{"name":name,"arguments":"{\"query\":\"hi\"}"}}]});
    assert_eq!(
        completion(calls("search"))?,
        Reply::Call {
            name: "search".into(),
            arguments: json!({"query":"hi"})
        }
    );
    assert!(completion(calls("bash")).is_err());
    let err = request(
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /other\r\nContent-Length: 6\r\n\r\nsecret",
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("307") && !err.contains("secret"));
    Ok(())
}

#[test]
fn compatible_server_receives_images_with_the_user_message() -> Result<()> {
    let reply = r#"{"choices":[{"message":{"content":"Photo"}}]}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
        reply.len()
    );
    let parts = json!([
        {"type":"text","text":"Describe"},
        {"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}
    ]);
    assert_eq!(
        request_with_content(&response, parts)?,
        Reply::Text("Photo".into())
    );
    Ok(())
}

#[test]
fn only_inline_images_increase_the_request_size_allowance() -> Result<()> {
    let url = format!("data:image/jpeg;base64,{}", "A".repeat(MAX_INPUT / 2));
    let image = json!({"type":"image_url","image_url":{"url":url}});
    let messages = [json!({"role":"user","content":[image,image]})];
    let mut body = json!({"messages":messages});
    assert!(payload(&body, &messages)?.len() > MAX_INPUT);
    body["instructions"] = Value::String("b".repeat(MAX_INPUT));
    assert!(payload(&body, &messages).is_err());
    let remote = [
        json!({"role":"user","content":[{"type":"image_url","image_url":{"url":"http://example.org/img"}}]}),
    ];
    assert!(payload(&json!({}), &remote).is_err());
    Ok(())
}

#[test]
fn cancel_precedes_sign_in_and_network() {
    let cancelled = AtomicBool::new(true);
    for chatgpt in [false, true] {
        let config = Config {
            chatgpt,
            ..Default::default()
        };
        assert!(
            complete(&config, &[], &[], &cancelled)
                .unwrap_err()
                .to_string()
                .contains("cancelled")
        );
    }
    assert!(login(&cancelled, || unreachable!()).is_err());
}

#[test]
fn chat_completion_streams_before_the_last_chunk_and_reads_actual_usage() -> Result<()> {
    // The second chunk cannot be read before the caller observes the first.
    // Split UTF-8 across reads too, as very small packets can do.
    let first = "data: {\"choices\":[{\"delta\":{\"content\":\"Café\"}}]}\r\n\r\n";
    let last = concat!(
        ": heartbeat\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\" 🍰\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":76,\"completion_tokens\":8},\n",
        "data: \"context_length\":16384}\n\n",
        "data: [DONE]\n\n"
    );
    let observed = Cell::new(false);
    struct Paced<'a>(&'a [u8], &'a Cell<bool>, usize);
    impl Read for Paced<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.len() <= self.2 {
                assert!(self.1.get(), "provider buffered the entire response");
            }
            if self.0.is_empty() {
                return Ok(0);
            }
            buf[0] = self.0[0];
            self.0 = &self.0[1..];
            Ok(1)
        }
    }
    let data = format!("{first}{last}");
    let config = Config::default();
    let mut deltas = Vec::new();
    let answer = completions::read(
        Paced(data.as_bytes(), &observed, last.len()),
        &config,
        &[],
        &AtomicBool::new(false),
        &mut |part| {
            observed.set(true);
            deltas.push(part.to_owned());
        },
    )?;
    assert_eq!(deltas, ["Café", " 🍰"]);
    assert_eq!(answer, Reply::Text("Café 🍰".into()));
    assert_eq!(config.usage(), Some((76, 8)));
    assert_eq!(config.context_limit(), Some(16384));
    Ok(())
}

#[test]
fn interrupted_and_cancelled_streams_cannot_finish_or_dispatch() -> Result<()> {
    let tools = [json!({"name":"search"})];
    let read = |s: &str| {
        completions::read(
            s.as_bytes(),
            &Config::default(),
            &tools,
            &AtomicBool::new(false),
            &mut |_| panic!("tool args in chat"),
        )
    };
    let call = |index, name: &str, args: &str| {
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"tool_calls":[{"index":index,"function":{"name":name,"arguments":args}}]}}]})
        )
    };
    let start = call(0, "sea", r#"{"query":"#);
    let end = call(0, "rch", r#""apple"}"#);
    let finish =
        "data: {\"choices\":[{\"finish_reason\":\"tool_calls\",\"delta\":{}}]}\n\ndata: [DONE]\n\n";
    assert_eq!(
        read(&format!("{start}{end}{finish}"))?,
        Reply::Call {
            name: "search".into(),
            arguments: json!({"query":"apple"})
        }
    );
    assert!(read(&format!("{start}{end}")).is_err());
    assert!(read(&format!("{start}{finish}")).is_err());
    assert!(read(&format!("{start}{}{finish}", call(1, "search", "{}"))).is_err());
    assert!(read(&format!("{}{finish}", call(0, "bash", "{}"))).is_err());
    let text = "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n";
    let cancel = AtomicBool::new(false);
    let mut seen = 0;
    let data = format!("{text}{text}data: [DONE]\n\n");
    let result = completions::read(
        data.as_bytes(),
        &Config::default(),
        &[],
        &cancel,
        &mut |_| {
            seen += 1;
            cancel.store(true, Ordering::Release);
        },
    );
    assert!(result.is_err());
    assert_eq!(seen, 1);
    assert!(
        completions::read(
            text.as_bytes(),
            &Config::default(),
            &[],
            &AtomicBool::new(false),
            &mut |_| {}
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn context_errors_are_distinct_and_do_not_expose_provider_text() {
    let body =
        json!({"error":{"code":"context_length_exceeded","message":"test secret"}}).to_string();
    let err = request(&format!(
        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ))
    .unwrap_err();
    assert!(context_overflow(&err));
    assert!(!err.to_string().contains("secret"));
}
