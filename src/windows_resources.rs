//! Both Windows binaries inherit their version from the Cargo workspace.
use std::{env, path::PathBuf, process::Command};

pub fn compile(directory: &str) -> Result<(), Box<dyn std::error::Error>> {
    if env::var("TARGET")? != "x86_64-pc-windows-gnu" {
        return Ok(());
    }
    println!("cargo:rerun-if-changed={directory}/parchment.ico");
    println!("cargo:rerun-if-changed={directory}/parchment.rc");

    let name = env!("CARGO_PKG_NAME");
    let version = env!("CARGO_PKG_VERSION");
    // The fixed fields in VS_VERSION_INFO are four unsigned 16-bit words.
    if version.split('.').count() != 3
        || !version.split('.').all(|part| part.parse::<u16>().is_ok())
    {
        return Err(format!("Expected a numeric Windows version X.Y.Z, got {version}").into());
    }
    let numbers = version.replace('.', ",");
    let resource = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("version.o");
    let status = Command::new("x86_64-w64-mingw32-windres")
        .current_dir(directory)
        .arg(format!("-DAPP_VERSION={version}"))
        .arg(format!("-DAPP_VERSION_NUMBERS={numbers},0"))
        .arg(format!("-DAPP_FILENAME={name}.exe"))
        .args(["-i", "parchment.rc", "-O", "coff", "-o"])
        .arg(&resource)
        .status()?;
    if !status.success() {
        return Err(format!("Failed to compile Windows resources for {name}").into());
    }
    println!("cargo:rustc-link-arg-bin={name}={}", resource.display());
    Ok(())
}
