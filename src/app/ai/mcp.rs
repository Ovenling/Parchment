//! The stdio adapter never opens SQLite. Only the open, opted-in notebook
//! can answer a workspace call, including when the file is encrypted.
use super::*;
use anyhow::ensure;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    net::{UnixListener, UnixStream},
};
use std::{
    io::{BufRead, BufReader, Read},
    sync::mpsc,
};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

const LIMIT: u64 = 1024 * 1024;
const DISCONNECTED: &str = "Open and unlock this workspace and enable local MCP in Settings → AI.";

fn socket(key: &str) -> Result<PathBuf> {
    ensure!(key.len() >= 24, DISCONNECTED);
    let root = parchment_sync::paths::runtime_dir()
        .context("A private runtime directory is required for local MCP")?;
    let dir = private_directory(root)?;
    Ok(dir.join(format!("m{}.sock", &key[..24])))
}

#[cfg(unix)]
fn private_directory(dir: PathBuf) -> Result<PathBuf> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "MCP needs a private Parchment runtime directory"
    );
    Ok(dir)
}

#[cfg(windows)]
fn private_directory(root: PathBuf) -> Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    // Windows enforces the file ACL on AF_UNIX clients. Keep the socket
    // in a dedicated, owner-only directory under the user's LocalAppData.
    let dir = root.join("mcp");
    fs::create_dir_all(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "MCP needs a private Parchment runtime directory"
    );
    crate::storage::restrict_directory(&dir)?;
    Ok(dir)
}

#[cfg(windows)]
fn is_socket(path: &Path, _: &fs::Metadata) -> bool {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };
    // Identify stale Winsock endpoints without following a reparse point
    // or deleting an unrelated file that happens to use the same name.
    const IO_REPARSE_TAG_AF_UNIX: u32 = 0x80000023;
    let Ok(file) = fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return false;
    };
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: file stays open and the tag buffer matches the requested class.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    ok != 0 && info.ReparseTag == IO_REPARSE_TAG_AF_UNIX
}

#[cfg(unix)]
fn is_socket(_: &Path, meta: &fs::Metadata) -> bool {
    meta.file_type().is_socket()
}

fn read_line(input: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    if input.take(LIMIT + 1).read_until(b'\n', &mut bytes)? == 0 {
        return Ok(None);
    }
    ensure!(bytes.len() as u64 <= LIMIT, "MCP message too large");
    Ok(Some(bytes))
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn rpc(request: &Value, call: impl FnOnce(&str, &Value) -> Result<Value>) -> Option<Value> {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request["method"].as_str();
    if request["jsonrpc"] != "2.0" || method.is_none() {
        return Some(error(id, -32600, "Invalid request"));
    }
    request.get("id")?;
    let params = &request["params"];
    let result = match method? {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| {
                    matches!(
                        *v,
                        "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                    )
                })
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":version,"capabilities":{"tools":{}},
                "serverInfo":{"name":"parchment","version":env!("CARGO_PKG_VERSION")},
                "instructions":"Tools act on the unlocked Parchment workspace. Changes can be reverted in Parchment."})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools::definitions()}),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            if !tools::definitions().iter().any(|d| d["name"] == name) {
                return Some(error(id, -32602, "Unknown workspace tool"));
            }
            let empty = json!({});
            let args = params.get("arguments").unwrap_or(&empty);
            if !args.is_object() {
                return Some(error(id, -32602, "Arguments must be an object"));
            }
            let (text, failed) = match call(name, args) {
                Ok(value) => (value.to_string(), false),
                Err(e) => (e.to_string(), true),
            };
            json!({"content":[{"type":"text","text":text}],"isError":failed})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

#[cfg(not(target_os = "android"))]
pub(in crate::app) fn stdio(path: &Path) -> Result<()> {
    let path = fs::canonicalize(path).context(DISCONNECTED)?;
    let addr = socket(&identity(&path))?;
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    while let Some(line) = read_line(&mut input)? {
        let reply = match serde_json::from_slice::<Value>(&line) {
            Err(_) => error(Value::Null, -32700, "Parse error"),
            Ok(req) if req.get("id").is_none() && req["method"].is_string() => continue,
            Ok(req) => {
                let response = (|| -> Result<Value> {
                    let mut s = UnixStream::connect(&addr)?;
                    let timeout = Some(Duration::from_secs(30));
                    s.set_read_timeout(timeout)?;
                    s.set_write_timeout(timeout)?;
                    s.write_all(&line)?;
                    s.shutdown(std::net::Shutdown::Write)?;
                    let bytes = read_line(&mut BufReader::new(s))?.context(DISCONNECTED)?;
                    Ok(serde_json::from_slice(&bytes)?)
                })();
                response.unwrap_or_else(|_| error(req["id"].clone(), -32002, DISCONNECTED))
            }
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}

pub(super) struct Request {
    value: Value,
    response: mpsc::SyncSender<Value>,
    expires: Instant,
}

impl Request {
    pub(super) fn respond(self, app: &mut Notebook) {
        if Instant::now() >= self.expires {
            return;
        }
        if let Some(answer) = rpc(&self.value, |name, args| app.ai_tool("MCP", name, args)) {
            let _ = self.response.try_send(answer);
        }
    }
}

pub(super) struct Server {
    inbox: mpsc::Receiver<Request>,
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = fs::remove_file(&self.path);
    }
}

impl Server {
    pub(super) fn next(&self) -> Option<Request> {
        self.inbox.try_recv().ok()
    }
    pub(super) fn listen(ctx: &egui::Context, key: &str) -> Result<Self> {
        Self::bind(ctx, socket(key)?)
    }
    fn bind(ctx: &egui::Context, path: PathBuf) -> Result<Self> {
        if let Ok(meta) = fs::symlink_metadata(&path) {
            ensure!(
                is_socket(&path, &meta)
                    && UnixStream::connect(&path)
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused),
                "Another MCP server owns this workspace"
            );
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        let (sender, inbox) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        let server = Self {
            path,
            inbox,
            stop: Arc::default(),
        };
        let stop = server.stop.clone();
        thread::Builder::new()
            .name("parchment-mcp".into())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let mut stream = match listener.accept() {
                        Ok((s, _)) => s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(60));
                            continue;
                        }
                        Err(_) => break,
                    };
                    // Winsock propagates the listener's nonblocking state.
                    #[cfg(windows)]
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    let timeout = Some(Duration::from_secs(3));
                    let _ = stream.set_read_timeout(timeout);
                    let _ = stream.set_write_timeout(timeout);
                    let Ok(Some(line)) = read_line(&mut BufReader::new(&stream)) else {
                        continue;
                    };
                    let Ok(value) = serde_json::from_slice(&line) else {
                        continue;
                    };
                    let (response, rx) = mpsc::sync_channel(1);
                    let wait = Duration::from_secs(25);
                    if sender
                        .try_send(Request {
                            value,
                            response,
                            expires: Instant::now() + wait,
                        })
                        .is_err()
                    {
                        continue;
                    }
                    ctx.request_repaint();
                    if let Ok(reply) = rx.recv_timeout(wait)
                        && !stop.load(Ordering::Acquire)
                    {
                        let _ = writeln!(stream, "{reply}");
                    }
                }
            })?;
        Ok(server)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handshake_and_allowlist_exclude_external_actions() {
        let call = |method: &str, args: Value| {
            rpc(
                &json!({"jsonrpc":"2.0","id":7,"method":method,"params":args}),
                |_, _| panic!("unexpected tool"),
            )
            .unwrap()
        };
        assert_eq!(
            call("initialize", json!({}))["result"]["serverInfo"]["name"],
            "parchment"
        );
        assert!(
            call("tools/list", json!({}))["result"]["tools"]
                .as_array()
                .unwrap()
                .len()
                >= 10
        );
        for name in ["bash", "web_search", "browse", "anything"] {
            assert_eq!(
                call("tools/call", json!({"name":name}))["error"]["code"],
                -32602
            );
        }
        assert!(
            rpc(
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                |_, _| unreachable!()
            )
            .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_runtime_directory_accessible_to_other_users() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let dir = root.path().join("app");
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        assert!(private_directory(dir).is_err());
        Ok(())
    }

    #[test]
    fn refuses_to_overwrite_a_non_socket_endpoint() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = private_directory(dir.path().join("app"))?.join("bridge");
        fs::write(&path, "not a socket")?;
        let ctx = egui::Context::default();
        assert!(Server::bind(&ctx, path.clone()).is_err());
        assert_eq!(fs::read_to_string(&path)?, "not a socket");
        Ok(())
    }

    #[test]
    fn bridge_edits_the_open_workspace_and_disconnects_on_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = private_directory(dir.path().join("app"))?.join("bridge");
        let ctx = egui::Context::default();
        let mut app = Notebook::open(&dir.path().join("notes"), None, false)?;
        let server = Server::bind(&ctx, path.clone())?;
        let mut id = 0;
        let mut request = |app: &mut Notebook, method: &str, params: Value| -> Result<Value> {
            id += 1;
            let mut client = UnixStream::connect(&path)?;
            client.set_read_timeout(Some(Duration::from_secs(4)))?;
            let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            writeln!(client, "{message}")?;
            client.shutdown(std::net::Shutdown::Write)?;
            server
                .inbox
                .recv_timeout(Duration::from_secs(4))?
                .respond(app);
            let bytes = read_line(&mut BufReader::new(client))?.context("Missing MCP response")?;
            let reply: Value = serde_json::from_slice(&bytes)?;
            assert_eq!(reply["id"], id);
            assert!(reply.get("error").is_none(), "{reply}");
            Ok(reply["result"].clone())
        };
        let listed = request(&mut app, "tools/list", json!({}))?;
        let tools = listed["tools"].as_array().unwrap();
        for name in ["copy_page", "move_page"] {
            assert!(tools.iter().any(|tool| tool["name"] == name), "{name}");
        }
        let mut call = |app: &mut Notebook, name: &str, arguments: Value| -> Result<Value> {
            let params = json!({"name":name,"arguments":arguments});
            let result = request(app, "tools/call", params)?;
            assert_eq!(result["isError"], false, "{name}: {result}");
            Ok(serde_json::from_str(
                result["content"][0]["text"].as_str().unwrap(),
            )?)
        };
        let home = app.recent_page.unwrap();
        let created = call(
            &mut app,
            "create_page",
            json!({"title":"From harness","text":"Original paragraph","parent_id":home}),
        )?;
        let source: Id = serde_json::from_value(created["page_id"].clone())?;
        assert_eq!(app.workspace.pages[&source].title, "From harness");
        let before = app.workspace.clone();
        let copied = call(
            &mut app,
            "copy_page",
            json!({"page_id":source,"title":"Independent copy"}),
        )?;
        let copy: Id = serde_json::from_value(copied["page_id"].clone())?;
        let copy_change = app.ai.changes[0].id;
        assert_ne!(source, copy);
        assert_eq!(app.workspace.parent(copy), Some(home));
        let page = &app.workspace.pages[&copy];
        assert_eq!(page.title, "Independent copy");
        assert_eq!(page.blocks[0].text.plain(), "Original paragraph");
        assert_ne!(page.blocks[0].id, app.workspace.pages[&source].blocks[0].id);
        assert_eq!(Store::open(app.store.path())?.1, app.workspace);

        call(
            &mut app,
            "move_page",
            json!({"page_id":copy,"parent_id":source}),
        )?;
        let move_change = app.ai.changes[0].id;
        assert_eq!(app.workspace.parent(copy), Some(source));
        assert_eq!(Store::open(app.store.path())?.1, app.workspace);
        call(
            &mut app,
            "move_page",
            json!({"page_id":copy,"parent_id":null}),
        )?;
        assert_eq!(app.workspace.pages[&copy].parent, None);
        assert_eq!(Store::open(app.store.path())?.1, app.workspace);

        assert!(app.revert_ai(copy_change).is_err());
        app.revert_ai(app.ai.changes[0].id)?;
        assert_eq!(app.workspace.parent(copy), Some(source));
        app.revert_ai(move_change)?;
        assert_eq!(app.workspace.parent(copy), Some(home));
        app.revert_ai(copy_change)?;
        assert_eq!(app.workspace, before);
        assert_eq!(Store::open(app.store.path())?.1, before);
        app.ai.server = Some(server);
        app.reset_ai(&ctx);
        assert!(!path.exists());
        Ok(())
    }
}
