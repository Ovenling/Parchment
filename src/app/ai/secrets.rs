//! API keys and OAuth credentials are held by the desktop secret service.
//! Only an opaque slot name goes into command arguments or device settings.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::Write,
    process::{Command, Stdio},
};
use zeroize::Zeroizing;

fn command(action: &str, name: &str) -> Command {
    let mut cmd = Command::new(option_env!("PARCHMENT_SECRET_TOOL").unwrap_or("secret-tool"));
    cmd.arg(action);
    if action == "store" {
        cmd.arg("--label=Parchment AI");
    }
    cmd.args(["application", crate::theme::APP_ID, "ai-slot", name])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null());
    cmd
}
const UNAVAILABLE: &str = "Unlock your desktop keyring and ensure secret-tool is installed.";
pub(super) fn set(name: &str, value: Option<&str>) -> Result<()> {
    if let Some(value) = value {
        let mut child = command("store", name)
            .stdin(Stdio::piped())
            .spawn()
            .context(UNAVAILABLE)?;
        let encoded = Zeroizing::new(STANDARD.encode(value));
        let sent = child
            .stdin
            .take()
            .context(UNAVAILABLE)?
            .write_all(encoded.as_bytes());
        let status = child.wait()?;
        sent?;
        ensure!(status.success(), UNAVAILABLE);
    } else {
        let status = command("clear", name).status().context(UNAVAILABLE)?;
        ensure!(status.success() || status.code() == Some(1), UNAVAILABLE);
    }
    Ok(())
}

pub(super) fn get(name: &str) -> Result<Option<Zeroizing<String>>> {
    let output = command("lookup", name)
        .stdout(Stdio::piped())
        .output()
        .context(UNAVAILABLE)?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    ensure!(output.status.success(), UNAVAILABLE);
    let encoded = Zeroizing::new(output.stdout);
    let raw = STANDARD
        .decode(encoded.trim_ascii())
        .context("Could not read the stored AI credential")?;
    Ok(Some(Zeroizing::new(String::from_utf8(raw)?)))
}
