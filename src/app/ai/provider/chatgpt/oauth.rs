//! Public-client loopback OAuth. Only the short-lived local start URL is
//! passed to the system browser. Login hints never appear in process arguments.
use super::*;
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature,
};
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::{
    collections::BTreeMap,
    io::Read,
    net::{TcpListener, TcpStream},
    thread,
    time::Instant,
};

const INITIAL: &str = "dynamic_agent_client";
const INVALID: &str = "ChatGPT identity verification failed.";
const KEYS: &str = "https://auth.openai.com/.well-known/jwks.json";
const FETCH_KEYS: &str = "Couldn’t load ChatGPT’s verification keys";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const BROWSER_HEADERS: &str =
    "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close";

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("No random source available."))?;
    Ok(B64.encode(bytes))
}

fn authorize_url(
    reg: &Registration,
    old: Option<&Session>,
    redirect: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
) -> Result<Url> {
    let mut url = Url::parse("https://auth.openai.com/api/accounts/authorize")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", reg.client.as_deref().unwrap_or(INITIAL)),
        ("ext_agent_host_id", reg.host.as_str()),
        ("response_type", "code"),
        ("redirect_uri", redirect),
        ("scope", SCOPE),
        ("resource", RESOURCE),
        ("state", state),
        ("nonce", nonce),
        ("code_challenge_method", "S256"),
        (
            "code_challenge",
            &B64.encode(Sha256::digest(verifier.as_bytes())),
        ),
    ]);
    if reg.client.is_none() {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "Parchment");
    } else if let Some(previous) = old {
        url.query_pairs_mut()
            .append_pair("id_token_hint", &previous.identity);
        if !previous.sharing() {
            url.query_pairs_mut().append_pair("prompt", "consent");
        }
    }
    Ok(url)
}

pub(super) struct Callback {
    pub client: String,
    pub code: String,
    pub verifier: String,
    pub nonce: String,
    pub redirect: String,
}

impl Drop for Callback {
    fn drop(&mut self) {
        self.code.zeroize();
        self.verifier.zeroize();
    }
}

// The browser only delivered a callback. Only the app can report a saved
// account. Never put the URL, code, or provider error in this document.
fn browser_reply(stream: &mut impl Write, accepted: bool) -> std::io::Result<()> {
    let (status, heading, detail) = if accepted {
        (
            "202 Accepted",
            "Return to Parchment",
            "Switch back to the app now to finish signing in. Keep Parchment open until your account appears in Settings.",
        )
    } else {
        (
            "400 Bad Request",
            "Sign-in didn’t finish",
            "Return to Parchment and choose Continue with ChatGPT to try again.",
        )
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\n{BROWSER_HEADERS}\r\n\
        Content-Type: text/html; charset=utf-8\r\n\
        Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\r\n\
        <!doctype html><html lang=en><meta name=viewport content='width=device-width, initial-scale=1'>\
        <meta name=color-scheme content='light dark'><title>{heading}</title>\
        <style>body{{font:17px/1.55 system-ui,sans-serif;max-width:26em;margin:12vh auto;padding:0 24px}}\
        h1{{font-size:1.5em;line-height:1.2;letter-spacing:-.02em}}</style>\
        <main><h1>{heading}</h1><p>{detail}</p></main></html>"
    )
}

fn query(
    target: &str,
    expected_state: &str,
    existing: Option<&str>,
) -> Result<Option<(String, String)>> {
    let Some(params) = target.strip_prefix("/auth/callback?") else {
        return Ok(None);
    };
    let mut map = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(params.as_bytes()) {
        if map.insert(key, value).is_some() {
            return Ok(None);
        }
    }
    if map.get("state").map(|s| s.as_ref()) != Some(expected_state) {
        return Ok(None);
    }
    ensure!(
        !map.contains_key("error"),
        "ChatGPT sign-in was declined or cancelled."
    );
    let client = map
        .get("client_id")
        .map(|s| s.as_ref())
        .or(existing)
        .context("No client ID returned.")?;
    ensure!(
        client != INITIAL && !client.is_empty() && existing.is_none_or(|saved| saved == client),
        "ChatGPT registration mismatch."
    );
    let code = map
        .get("code")
        .filter(|c| !c.is_empty())
        .context("No authorization code returned.")?;
    Ok(Some((client.into(), code.to_string())))
}

fn request_target(stream: &mut TcpStream, host: &str) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut bytes = Vec::new();
    let mut buf = [0; 2048];
    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
        if bytes.len() >= 16384 {
            return None;
        }
        stream
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    let mut lines = std::str::from_utf8(&bytes).ok()?.lines();
    let target = lines.next()?.strip_prefix("GET ")?.split_once(' ')?.0;
    let mut hosts = lines.take_while(|l| !l.is_empty()).filter_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("host").then(|| value.trim())
    });
    (hosts.next() == Some(host) && hosts.next().is_none()).then(|| target.to_owned())
}

#[cfg(windows)]
fn open_browser(address: &str) -> Result<()> {
    use std::ptr;
    use windows_sys::Win32::{
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };

    let uri: Vec<u16> = address.encode_utf16().chain([0]).collect();
    // SAFETY: This runs on a dedicated sign-in thread. The only parameter
    // is a NUL-terminated local URL generated from our listener and nonce.
    let status = unsafe {
        let init = CoInitializeEx(
            ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        ensure!(init >= 0, "Couldn’t start the Windows browser integration.");
        let result = ShellExecuteW(
            ptr::null_mut(),
            windows_sys::w!("open"),
            uri.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
        CoUninitialize();
        result as isize
    };
    ensure!(
        status > 32,
        "Couldn’t open the browser for ChatGPT sign-in."
    );
    Ok(())
}

pub(super) fn authorize(
    reg: &Registration,
    old: Option<&Session>,
    cancel: &AtomicBool,
) -> Result<Callback> {
    let listener =
        TcpListener::bind(("127.0.0.1", 0)).context("Couldn’t open a local ChatGPT callback.")?;
    listener.set_nonblocking(true)?;
    let host = listener.local_addr()?.to_string();
    let redirect = format!("http://{host}/auth/callback");
    let (state, nonce, verifier) = (random()?, random()?, random()?);
    let url = authorize_url(reg, old, &redirect, &state, &nonce, &verifier)?;
    let start = format!("/start/{}", random()?);
    check(cancel)?;
    #[cfg(target_os = "android")]
    crate::android::call("url", &format!("http://{host}{start}"))?;
    #[cfg(windows)]
    open_browser(&format!("http://{host}{start}"))?;
    #[cfg(target_os = "linux")]
    let rx = {
        let mut browser = Command::new("xdg-open")
            .arg(format!("http://{host}{start}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Couldn’t open the browser for ChatGPT sign-in.")?;
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(browser.wait().is_ok_and(|s| s.success()));
        });
        rx
    };
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        check(cancel)?;
        #[cfg(target_os = "linux")]
        ensure!(
            rx.try_recv() != Ok(false),
            "Couldn’t open the browser for ChatGPT sign-in."
        );
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        let Some(target) = request_target(&mut stream, &host) else {
            continue;
        };
        if target == start {
            let _ = write!(
                stream,
                "HTTP/1.1 302 Found\r\n{BROWSER_HEADERS}\r\nLocation: {url}\r\n\r\n"
            );
            continue;
        }
        let (client, code) = match query(&target, &state, reg.client.as_deref()) {
            Ok(Some(fields)) => fields,
            Ok(None) => {
                let _ = write!(
                    stream,
                    "HTTP/1.1 400 Bad Request\r\n{BROWSER_HEADERS}\r\n\r\n"
                );
                continue;
            }
            Err(error) => {
                let _ = browser_reply(&mut stream, false);
                return Err(error);
            }
        };
        let _ = browser_reply(&mut stream, true);
        return Ok(Callback {
            client,
            code,
            nonce,
            verifier,
            redirect,
        });
    }
    bail!("ChatGPT sign-in timed out. Try again.")
}

#[derive(Deserialize)]
pub(super) struct Tokens {
    token_type: String,
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    scope: Option<String>,
    id_token: Option<String>,
}

// An expired authorization code does not invalidate an existing session.
// Only definitive rejection of a refresh grant should clear its tokens.
fn invalid_refresh(fields: &[(&str, &str)], status: u16, body: &Value) -> bool {
    if !fields.contains(&("grant_type", "refresh_token"))
        || !(400..500).contains(&status)
        || matches!(status, 408 | 425 | 429)
    {
        return false;
    }
    let code = body["error"]["code"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .or_else(|| body["code"].as_str());
    matches!(
        code,
        Some(
            "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
        )
    )
}

// Never display a raw request, URL, response body or transport error from
// an account operation. Any of those can contain private sign-in material.
fn network_error(step: &str, error: ureq::Error) -> anyhow::Error {
    use std::io::ErrorKind;
    let reason = match error {
        ureq::Error::HostNotFound | ureq::Error::Timeout(ureq::Timeout::Resolve) => {
            "Couldn’t resolve auth.openai.com. Check the network’s DNS settings."
        }
        ureq::Error::Timeout(_) => "The connection timed out. Try again.",
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::TlsRequired => {
            "Couldn’t establish a secure connection. Check your device clock and network."
        }
        ureq::Error::Io(e) => match e.kind() {
            ErrorKind::PermissionDenied => {
                "Network access was denied. Check Parchment’s data permissions."
            }
            ErrorKind::TimedOut | ErrorKind::WouldBlock => "The connection timed out. Try again.",
            ErrorKind::NetworkUnreachable | ErrorKind::NetworkDown | ErrorKind::HostUnreachable => {
                "The network can’t reach auth.openai.com. Reconnect or try another network."
            }
            ErrorKind::InvalidData => {
                "The secure connection returned invalid data. Check your device clock and network."
            }
            ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::UnexpectedEof
            | ErrorKind::BrokenPipe => "The connection closed unexpectedly. Try again.",
            ErrorKind::ConnectionRefused => "The connection to auth.openai.com was refused.",
            _ => "Couldn’t connect to auth.openai.com. Check your network and DNS settings.",
        },
        _ => "Couldn’t complete the request to auth.openai.com. Try again.",
    };
    anyhow!("{step}. {reason}")
}

pub(super) fn verification_keys() -> Result<Value> {
    let response = http(Duration::from_secs(15))
        .get(KEYS)
        .call()
        .map_err(|e| network_error(FETCH_KEYS, e))?;
    read_keys(response)
}

fn read_keys(mut response: ureq::http::Response<ureq::Body>) -> Result<Value> {
    let status = response.status();
    ensure!(
        status.is_success(),
        "{FETCH_KEYS} (HTTP {}). Try again later.",
        status.as_u16()
    );
    let bytes = response
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_to_vec()
        .map_err(|e| network_error(FETCH_KEYS, e))?;
    let invalid = "ChatGPT returned invalid verification keys. Check your network and try again.";
    let keys: Value = serde_json::from_slice(&bytes).map_err(|_| anyhow!(invalid))?;
    ensure!(
        keys["keys"]
            .as_array()
            .is_some_and(|items| items.iter().any(|key| key["kty"] == "RSA"
                && key["kid"].is_string()
                && key["n"].is_string()
                && key["e"].is_string())),
        invalid
    );
    Ok(keys)
}

pub(super) fn request(fields: &[(&str, &str)]) -> Result<Tokens> {
    let stage = if fields.contains(&("grant_type", "refresh_token")) {
        "Couldn’t refresh the ChatGPT session"
    } else {
        "Couldn’t exchange the ChatGPT sign-in code"
    };
    let body = Zeroizing::new(
        url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish(),
    );
    let mut response = http(Duration::from_secs(25))
        .post("https://auth.openai.com/api/accounts/oauth/token")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body.as_bytes())
        .map_err(|e| network_error(stage, e))?;
    let status = response.status().as_u16();
    let data = Zeroizing::new(
        response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|e| network_error(stage, e))?,
    );
    if status != 200 {
        let error = serde_json::from_slice::<Value>(&data).unwrap_or_default();
        if invalid_refresh(fields, status, &error) {
            secrets::set("chatgpt", None)?;
        }
        if status >= 500 || matches!(status, 408 | 425 | 429) {
            bail!(
                "ChatGPT authorization is temporarily unavailable (HTTP {status}). Try again later."
            );
        }
        bail!("ChatGPT authorization failed (HTTP {status}). {RECONNECT}");
    }
    serde_json::from_slice(&data).map_err(|_| anyhow!("Invalid ChatGPT authorization response."))
}

pub(super) fn revoke(token: &str, client: &str) -> bool {
    let form = Zeroizing::new(
        url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("client_id", client),
                ("token", token),
                ("token_type_hint", "refresh_token"),
            ])
            .finish(),
    );
    // Revocation endpoint from the production OpenID discovery document.
    for attempt in 0..2 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(350));
        }
        match http(Duration::from_secs(6))
            .post("https://auth.openai.com/api/accounts/oauth/revoke")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(form.as_bytes())
        {
            Ok(response) if response.status().as_u16() == 200 => return true,
            Ok(response) if !response.status().is_server_error() => return false,
            _ => {}
        }
    }
    false
}

fn claims(jwt: &str, jwks: &Value, client: &str, nonce: Option<&str>) -> Result<Value> {
    let (signed, sig) = jwt.rsplit_once('.').context(INVALID)?;
    let (header, payload) = signed.split_once('.').context(INVALID)?;
    let decode = |s: &str| B64.decode(s).map_err(|_| anyhow!(INVALID));
    let header: Value = serde_json::from_slice(&decode(header)?).map_err(|_| anyhow!(INVALID))?;
    ensure!(
        header["alg"] == "RS256" && header["kid"].is_string() && header["crit"].is_null(),
        INVALID
    );
    let key = jwks["keys"]
        .as_array()
        .context(INVALID)?
        .iter()
        .find(|key| {
            key["kid"] == header["kid"]
                && key["kty"] == "RSA"
                && (key["use"].is_null() || key["use"] == "sig")
                && (key["alg"].is_null() || key["alg"] == "RS256")
        })
        .context(INVALID)?;
    signature::RsaPublicKeyComponents {
        n: decode(key["n"].as_str().context(INVALID)?)?,
        e: decode(key["e"].as_str().context(INVALID)?)?,
    }
    .verify(
        &signature::RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(sig)?,
    )
    .map_err(|_| anyhow!(INVALID))?;
    let claims: Value = serde_json::from_slice(&decode(payload)?).map_err(|_| anyhow!(INVALID))?;
    validate(&claims, client, nonce, Utc::now().timestamp())?;
    Ok(claims)
}

fn validate(c: &Value, client: &str, nonce: Option<&str>, now: i64) -> Result<()> {
    let audience = c["aud"] == client
        || c["aud"].as_array().is_some_and(|items| {
            items.iter().any(|v| v == client) && (items.len() == 1 || c["azp"] == client)
        });
    ensure!(
        c["iss"] == ISSUER
            && audience
            && (c["azp"].is_null() || c["azp"] == client)
            && c["exp"].as_i64().is_some_and(|exp| exp > now)
            && (c["nbf"].is_null() || c["nbf"].as_i64().is_some_and(|nbf| nbf <= now + 60))
            && c["iat"].as_i64().is_some_and(|iat| iat <= now + 60)
            && c["sub"].as_str().is_some_and(|sub| !sub.is_empty())
            && nonce.is_none_or(|nonce| c["nonce"] == nonce),
        INVALID
    );
    Ok(())
}

pub(super) enum Grant<'a> {
    Login { callback: &'a Callback, keys: Value },
    Refresh(&'a Session),
}

pub(super) fn verify(tokens: Tokens, grant: Grant<'_>) -> Result<Session> {
    ensure!(
        tokens.token_type.eq_ignore_ascii_case("Bearer")
            && tokens.expires_in > 0
            && !tokens.access_token.is_empty(),
        INVALID
    );
    let (client, old) = match &grant {
        Grant::Login { callback, .. } => (callback.client.as_str(), None),
        Grant::Refresh(previous) => (previous.client.as_str(), Some(*previous)),
    };
    let (identity, subject, email) = if let Some(jwt) = tokens.id_token {
        let c = match &grant {
            Grant::Login { callback, keys } => claims(&jwt, keys, client, Some(&callback.nonce))?,
            Grant::Refresh(_) => claims(&jwt, &verification_keys()?, client, None)?,
        };
        let sub = c["sub"].as_str().context(INVALID)?;
        ensure!(old.is_none_or(|saved| saved.subject == sub), INVALID);
        (jwt, sub.to_owned(), c["email"].as_str().map(str::to_owned))
    } else {
        let old = old.context(INVALID)?;
        (old.identity.clone(), old.subject.clone(), old.email.clone())
    };
    Ok(Session {
        client: client.into(),
        subject,
        email,
        identity,
        access: tokens.access_token,
        scope: tokens
            .scope
            .or_else(|| old.map(|s| s.scope.clone()))
            .unwrap_or_default(),
        refresh: tokens
            .refresh_token
            .or_else(|| old.and_then(|s| s.refresh.clone())),
        expires_at: Utc::now()
            .timestamp()
            .checked_add(tokens.expires_in)
            .context(INVALID)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_distinguishes_handoff_from_completed_sign_in() -> Result<()> {
        for (accepted, status, text) in [
            (true, "202 Accepted", "Return to Parchment"),
            (false, "400 Bad Request", "Sign-in didn’t finish"),
        ] {
            let mut response = Vec::new();
            browser_reply(&mut response, accepted)?;
            let response = String::from_utf8(response)?;
            assert!(response.starts_with(&format!("HTTP/1.1 {status}")));
            assert!(response.contains("Cache-Control: no-store"));
            assert!(response.contains("Referrer-Policy: no-referrer"));
            assert!(response.contains("width=device-width"));
            assert!(response.contains(text));
        }
        Ok(())
    }

    #[test]
    fn key_check_rejects_http_errors_and_captive_portals_without_echoing_bodies() -> Result<()> {
        let response = |status, body: &str| {
            ureq::http::Response::builder()
                .status(status)
                .body(ureq::Body::builder().data(body.as_bytes().to_vec()))
                .unwrap()
        };
        let keys = r#"{"keys":[{"kty":"RSA","kid":"test","n":"abc","e":"AQAB"}]}"#;
        assert_eq!(read_keys(response(200u16, keys))?["keys"][0]["kid"], "test");
        for status in [302, 403, 429, 503] {
            let message = read_keys(response(status, "private server response"))
                .unwrap_err()
                .to_string();
            assert!(message.contains(&format!("HTTP {status}")));
            assert!(!message.contains("private"));
        }
        for invalid in [
            "<html>private login page</html>",
            "{}",
            r#"{"keys":[]}"#,
            r#"{"keys":[{}]}"#,
        ] {
            let message = read_keys(response(200, invalid)).unwrap_err().to_string();
            assert!(message.contains("verification keys"));
            assert!(!message.contains("private"));
        }
        Ok(())
    }

    #[test]
    fn sign_in_errors_identify_the_stage_without_including_transport_secrets() {
        let denied = ureq::Error::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "private detail",
        ));
        let error = network_error(FETCH_KEYS, denied).to_string();
        assert!(error.contains(FETCH_KEYS) && error.contains("denied"));
        assert!(!error.contains("private detail"));
        let error = network_error(
            "Token exchange",
            ureq::Error::Timeout(ureq::Timeout::Resolve),
        )
        .to_string();
        assert!(error.contains("Token exchange") && error.contains("DNS"));
    }

    #[test]
    fn only_terminal_refresh_errors_clear_credentials() {
        let refresh = [("grant_type", "refresh_token")];
        let login = [("grant_type", "authorization_code")];
        for code in [
            "invalid_grant",
            "invalid_refresh_token",
            "token_expired",
            "refresh_token_expired",
            "refresh_token_invalidated",
            "refresh_token_reused",
        ] {
            for body in [
                json!({"error":code}),
                json!({"error":{"code":code}}),
                json!({"code":code}),
            ] {
                assert!(invalid_refresh(&refresh, 400, &body));
                assert!(invalid_refresh(&refresh, 401, &body));
                assert!(!invalid_refresh(&login, 400, &body));
                for status in [302, 408, 425, 429, 503] {
                    assert!(!invalid_refresh(&refresh, status, &body));
                }
            }
        }
        for body in [
            Value::Null,
            json!({"error":"invalid_client"}),
            json!({"error":{"message":"token_expired"}}),
        ] {
            assert!(!invalid_refresh(&refresh, 400, &body));
        }
    }

    #[test]
    fn registration_pkce_is_fresh_and_callback_is_bound_to_the_client() -> Result<()> {
        let mut reg = Registration {
            host: uuid::Uuid::new_v4().urn().to_string(),
            client: None,
            identity_hash: None,
        };
        let uri = "http://127.0.0.1:8123/auth/callback";
        let verifier = random()?;
        assert!(verifier.len() >= 43 && verifier != random()?);
        let login = authorize_url(&reg, None, uri, "random", "once", &verifier)?;
        let fields = login.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(fields["client_id"], INITIAL);
        assert_eq!(fields["agent_name_hint"], "Parchment");
        assert_eq!(fields["ext_agent_host_id"], reg.host);
        assert_eq!(fields["scope"], SCOPE);
        assert_eq!(fields["resource"], RESOURCE);
        assert_eq!(fields["redirect_uri"], uri);
        assert_eq!(fields["nonce"], "once");
        assert_eq!(
            fields["code_challenge"],
            B64.encode(Sha256::digest(verifier.as_bytes()))
        );
        let callback = "/auth/callback?state=random&client_id=issued&code=abc%2Bd";
        assert_eq!(
            query(callback, "random", None)?,
            Some(("issued".into(), "abc+d".into()))
        );
        assert_eq!(query(callback, "other", None)?, None);
        assert_eq!(
            query(&format!("{callback}&state=extra"), "random", None)?,
            None
        );
        assert!(query(callback, "random", Some("different")).is_err());
        assert!(
            query(
                "/auth/callback?state=random&error=access_denied",
                "random",
                Some("issued")
            )
            .is_err()
        );
        assert!(query("/auth/callback?state=random&code=a", "random", None).is_err());
        assert_eq!(
            query(
                "/auth/callback?state=random&code=a",
                "random",
                Some("issued")
            )?,
            Some(("issued".into(), "a".into()))
        );
        reg.client = Some("issued".into());
        let login = authorize_url(&reg, None, uri, "next", "once", &verifier)?;
        assert!(!login.as_str().contains("agent_name_hint"));
        assert!(login.as_str().contains("client_id=issued"));
        Ok(())
    }

    #[test]
    fn signed_fixture_detects_a_forged_subject() -> Result<()> {
        // Public modulus and signature from an offline throwaway RSA key.
        let keys = json!({"keys":[{"kty":"RSA","e":"AQAB","kid":"test",
            "n":"sqYUuoJw5IWA1s_McG7uvD0OCnp9eePjDd2ayXjJDVT7n9PlPQ-FMaNeJhz-GrEYCt29xtjs1SP9slAt_dNY_7lMTnaezm-VF9_1I-RHtBxdywJDg1xxHwhuNU3m9Y3OrMNpZ8mLk6WYRcIA_ZL_QA7peB0klEXq_jZsAFR6B8M8XN6_w12IwUSzXSueJtAsNK2wBV4j1-uuN5PrxKu9CkkV3grNVAdYVqUAPd2QqLK706ABP87UWSHVUDYH7A5W67LnBUdSgxVOm-_c5Qty2Lv4UPp15_XqRR0OofcDYo72wSZkhpf1iFTVB-ON4yAohPcVDI_vyq_A8yGa1ieN5w"
        }]});
        let signature = "IQvRiZz_6qkFGEyEKHUxq0wx0bY6DqljQUWPE6aBUGNxgADM3L9vgvJL2m0PiWe27DZ5DGaHstORMJe8ZkLJi6c9vQ2DD8xU9pfZa818KtqZYPT4rRbHlgWr19rDvTRZnatmB-yLuVnSbh10HNTwT0KGi5UGMhttw6KVpBU1I0_pJpeVKfxt0b8kmwvRp0Mmtz0v0JVdxH7vwSkGdy3oxn344JWgKhfOSH2uBDDsZUZeQShD5RyAAtsXA5sfe9RXmlKcMP13p01hzhwx-kVs7r_-Owo9bosmsS8JNcoOhEoeDBhn1sGcpgPDf6xrsuIR8jRDk85y7Qynp5kV9NHdxQ";
        let header = B64.encode(r#"{"alg":"RS256","kid":"test"}"#);
        let payload = r#"{"iss":"https://auth.openai.com","sub":"test","aud":"local","nonce":"check","exp":4102444800,"iat":1}"#;
        let verify = |data: &str| {
            let token = format!("{header}.{}.{signature}", B64.encode(data.as_bytes()));
            claims(&token, &keys, "local", Some("check"))
        };
        assert_eq!(verify(payload)?["sub"], "test");
        assert!(verify(&payload.replace("test", "forged")).is_err());
        Ok(())
    }

    #[test]
    fn oidc_rejects_expired_or_misbound_identities_and_unsigned_tokens() -> Result<()> {
        let good =
            json!({"iss":ISSUER,"sub":"test","aud":"client","nonce":"n","exp":1001,"iat":900});
        validate(&good, "client", Some("n"), 1000)?;
        for (key, value) in [
            ("iss", json!("https://auth.openai.com.invalid")),
            ("aud", json!("other")),
            ("nonce", json!("n2")),
            ("sub", json!("")),
            ("exp", json!(1000)),
            ("iat", json!(2000)),
            ("azp", json!("other")),
            ("aud", json!(["client", "other"])),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            assert!(validate(&bad, "client", Some("n"), 1000).is_err(), "{key}");
        }
        for alg in ["none", "RS256"] {
            let header = B64.encode(json!({"alg":alg,"kid":"x"}).to_string());
            let jwt = format!("{header}.{}.YQ", B64.encode(good.to_string()));
            let jwks = json!({"keys":[{"kid":"x","kty":"RSA","n":"AQAB","e":"AQAB"}]});
            assert!(claims(&jwt, &jwks, "client", Some("n")).is_err());
        }
        Ok(())
    }

    #[test]
    fn token_rotation_preserves_binding_and_requires_granted_scope() -> Result<()> {
        let old = Session {
            client: "abc".into(),
            subject: "a".into(),
            email: None,
            identity: "id".into(),
            refresh: Some("old".into()),
            access: "stale".into(),
            expires_at: 0,
            scope: SCOPE.into(),
        };
        let tokens = || Tokens {
            token_type: "Bearer".into(),
            expires_in: 3600,
            access_token: "new".into(),
            refresh_token: Some("rotated".into()),
            scope: None,
            id_token: None,
        };
        let current = verify(tokens(), Grant::Refresh(&old))?;
        assert!(current.sharing());
        assert_eq!(current.refresh.as_deref(), Some("rotated"));
        assert_eq!(current.subject, old.subject);
        let identity_only = verify(
            Tokens {
                scope: Some("openid profile".into()),
                ..tokens()
            },
            Grant::Refresh(&old),
        )?;
        assert!(!identity_only.sharing());
        let callback = Callback {
            client: old.client.clone(),
            code: "code".into(),
            verifier: "verifier".into(),
            nonce: "nonce".into(),
            redirect: "http://127.0.0.1:8123/auth/callback".into(),
        };
        assert!(
            verify(
                tokens(),
                Grant::Login {
                    callback: &callback,
                    keys: json!({})
                }
            )
            .is_err()
        );
        Ok(())
    }
}
