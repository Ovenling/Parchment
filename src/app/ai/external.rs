//! Chat-only, one-shot operations. The caller displays the exact arguments
//! and consumes a fresh approval before entering this module. MCP has no
//! dispatch path here.
use crate::bookmarks::{bookmark_url, public_web_request, public_web_url};
use anyhow::{Context, Result, bail, ensure};
use scraper::{ElementRef, Html, Selector};
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
};
use url::Url;

pub(super) fn definitions() -> Vec<Value> {
    [
        ("web_search", "query", "Send a short search query to DuckDuckGo and return public web results. Requires permission each time."),
        ("browse","url","Read one public HTTP(S) page as text without following redirects, running scripts or loading linked resources. Requires permission each time."),
        #[cfg(target_os="linux")]
        ("bash","command","Run the exact noninteractive Bash command in the user's home directory for up to 30 seconds. Requires permission each time."),
    ].into_iter().map(|(name,key,description)|json!({
        "name":name,"description":description,"inputSchema":{
            "type":"object","properties":{(key):{"type":"string"}},"required":[key],"additionalProperties":false
        }
    })).collect()
}

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
    Ok(())
}

pub(super) fn input<'a>(name: &str, args: &'a Value) -> Result<&'a str> {
    let (key, max) = match name {
        "web_search" => ("query", 512),
        "browse" => ("url", 8192),
        "bash" => ("command", 16384),
        _ => bail!("Unknown external tool"),
    };
    ensure!(
        args.as_object().is_some_and(|obj| obj.len() == 1),
        "Expected only {key}"
    );
    let input = args[key]
        .as_str()
        .with_context(|| format!("Expected {key}"))?;
    ensure!(
        !input.trim().is_empty() && input.len() <= max && !input.contains('\0'),
        "Invalid or oversized {key}"
    );
    Ok(input)
}

pub(super) fn execute(name: &str, args: &Value, cancel: &AtomicBool) -> Result<Value> {
    check(cancel)?;
    let input = input(name, args)?;
    if name == "bash" {
        return bash(input, cancel);
    }
    let search = name == "web_search";
    let mut url = if search {
        let mut url = Url::parse("https://html.duckduckgo.com/html/")?;
        url.query_pairs_mut().append_pair("q", input);
        url
    } else {
        bookmark_url(input).context("Expected a public HTTP(S) URL without credentials")?
    };
    url.set_fragment(None);
    check(cancel)?;
    let response = public_web_request(&url)?;
    check(cancel)?;
    if response.status().is_redirection() {
        let redirect = response
            .headers()
            .get(ureq::http::header::LOCATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|location| url.join(location).ok())
            .filter(public_web_url)
            .context("The site returned a blocked redirect")?;
        return Ok(
            json!({"redirect":redirect.as_str(),"note":"The redirect was not followed. A separate browse request requires new permission."}),
        );
    }
    ensure!(
        response.status().is_success(),
        "Web request failed with {}",
        response.status()
    );
    let body = response.into_body();
    let mime = body.mime_type().unwrap_or("text/html").to_ascii_lowercase();
    let html = matches!(mime.as_str(), "text/html" | "application/xhtml+xml");
    ensure!(
        html || (!search && (mime.starts_with("text/") || mime == "application/json")),
        "This resource is not a text document"
    );
    // Restrict both wire bytes and decoded output. The HTTP deadline
    // also covers stalled reads, even when there is no Content-Length.
    let mut reader = body
        .into_with_config()
        .limit(2 * 1024 * 1024)
        .reader()
        .take(768 * 1024);
    let mut data = Vec::new();
    let mut buf = [0; 8192];
    loop {
        check(cancel)?;
        let count = reader.read(&mut buf)?;
        if count == 0 {
            break;
        }
        data.extend_from_slice(&buf[..count]);
    }
    check(cancel)?;
    let source = String::from_utf8_lossy(&data);
    let result = if search {
        search_results(&url, &source)?
    } else if html {
        document(&url, &source)
    } else {
        json!({"url":url.as_str(),"text":source.chars().take(24000).collect::<String>()})
    };
    check(cancel)?;
    Ok(result)
}

fn visible(el: ElementRef<'_>, max: usize) -> String {
    let mut text = String::new();
    for node in el.descendants() {
        let Some(s) = node.value().as_text() else {
            continue;
        };
        if node.ancestors().filter_map(ElementRef::wrap).any(|p| {
            matches!(
                p.value().name(),
                "script" | "style" | "noscript" | "template" | "svg" | "iframe"
            ) || p.attr("hidden").is_some()
                || p.attr("aria-hidden") == Some("true")
        }) {
            continue;
        }
        for word in s.split_whitespace() {
            if text.len() + word.len() + 1 > max {
                let remaining = max.saturating_sub(text.len() + 1);
                if remaining > 0 {
                    text.push(' ');
                    text.push_str(&word[..word.floor_char_boundary(remaining)]);
                }
                return text;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    text
}

fn document(url: &Url, source: &str) -> Value {
    let doc = Html::parse_document(source);
    let title = doc
        .select(&Selector::parse("title").unwrap())
        .next()
        .map(|e| visible(e, 256));
    let body = doc
        .select(&Selector::parse("main, article").unwrap())
        .next()
        .unwrap_or_else(|| doc.root_element());
    let links = body
        .select(&Selector::parse("a[href]").unwrap())
        .filter_map(|a| {
            let target = url.join(a.attr("href")?).ok()?;
            (public_web_url(&target) && target.as_str().len() <= 1024)
                .then(|| json!({"url":target.as_str(),"label":visible(a,120)}))
        })
        .take(12)
        .collect::<Vec<_>>();
    json!({"url":url.as_str(),"title":title,"text":visible(body,24000),"links":links})
}

fn search_results(base: &Url, source: &str) -> Result<Value> {
    let doc = Html::parse_document(source);
    let link = Selector::parse("a.result__a").unwrap();
    let snippet = Selector::parse(".result__snippet").unwrap();
    let mut results = vec![];
    for result in doc.select(&Selector::parse(".result").unwrap()) {
        let Some(anchor) = result.select(&link).next() else {
            continue;
        };
        let Some(target) = anchor.attr("href").and_then(|s| base.join(s).ok()) else {
            continue;
        };
        let redirect = target
            .query_pairs()
            .find(|(k, _)| k == "uddg")
            .and_then(|(_, ref v)| bookmark_url(v));
        let url = redirect.as_ref().unwrap_or(&target);
        if !public_web_url(url) || url.as_str().len() > 2048 {
            continue;
        }
        let description = result.select(&snippet).next().map(|e| visible(e, 500));
        results.push(json!({"url":url.as_str(),"title":visible(anchor,240),"snippet":description}));
        if results.len() == 8 {
            break;
        }
    }
    ensure!(
        !results.is_empty() || source.contains("no-results"),
        "The search engine returned no readable results. Try again later."
    );
    Ok(json!({"results":results}))
}

#[cfg(target_os = "linux")]
fn bash(command: &str, cancel: &AtomicBool) -> Result<Value> {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .context("No home directory is set")?;
    bash_in(command, cancel, &home)
}

#[cfg(target_os = "linux")]
fn bash_in(command: &str, cancel: &AtomicBool, home: &std::path::Path) -> Result<Value> {
    use rustix::{
        fs::{OFlags, fcntl_setfl},
        process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid},
    };
    use std::{
        env, io,
        os::unix::process::CommandExt,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    let (mut output, writer) = io::pipe()?;
    fcntl_setfl(&output, OFlags::NONBLOCK)?;
    check(cancel)?;
    // Avoid inheriting model credentials, API tokens, startup hooks or
    // stdin. This still runs as the current user, not in a sandbox.
    let mut child = Command::new("bash")
        .args(["--noprofile", "--norc", "-c", command])
        .env_clear()
        .env("HOME", home)
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("LANG", "C.UTF-8")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .process_group(0)
        .spawn()
        .context("Cannot start Bash")?;
    let pid = Pid::from_child(&child);
    let until = Instant::now() + Duration::from_secs(30);
    let mut bytes = vec![];
    let mut buf = [0; 8192];
    let read = (|| -> Result<()> {
        loop {
            check(cancel)?;
            ensure!(Instant::now() < until, "Command exceeded 30 seconds");
            match output.read(&mut buf) {
                Ok(n) if n > 0 => {
                    ensure!(bytes.len() + n <= 65536, "Command output exceeded 64 KiB");
                    bytes.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e.into()),
                _ => {}
            }
            // Keep the child unreaped until group cleanup so its PID cannot
            // have been recycled. This also handles an inherited open pipe.
            let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            if waitid(WaitId::Pid(pid), flags)?.is_some() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(15));
        }
    })();
    // Reap the group leader only after stopping descendants on every exit.
    let _ = kill_process_group(pid, Signal::KILL);
    let status = child.wait()?;
    read?;
    // Drain bytes written between our last read and process exit.
    while let Ok(n) = output.read(&mut buf) {
        if n == 0 {
            break;
        }
        ensure!(bytes.len() + n <= 65536, "Command output exceeded 64 KiB");
        bytes.extend_from_slice(&buf[..n]);
    }
    check(cancel)?;
    Ok(json!({"exit_code":status.code(),"output":String::from_utf8_lossy(&bytes)}))
}

#[cfg(not(target_os = "linux"))]
fn bash(_: &str, _: &AtomicBool) -> Result<Value> {
    bail!("Bash is only supported on Linux")
}

#[cfg(test)]
mod tests;
