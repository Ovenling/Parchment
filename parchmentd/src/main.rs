#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{env, process::ExitCode};

#[cfg(not(windows))]
const HELP: &str = "Parchment background LAN sync\n\nUsage: parchmentd [--shortcuts]\n\nUse --shortcuts for Quick capture without LAN sync.\nEnable individual workspaces in Parchment under Settings → LAN sync.";

#[cfg(windows)]
const HELP: &str = "Parchment background LAN sync\n\nUsage: parchmentd [--stop]\n\nEnable individual workspaces in Parchment under Settings → LAN sync.";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    if let Some(arg) = args.next() {
        #[cfg(target_os = "linux")]
        if arg == "--shortcuts" && args.next().is_none() {
            return finish(parchment_sync::background::quick::run());
        }
        #[cfg(windows)]
        if arg == "--stop" && args.next().is_none() {
            return finish(parchment_sync::background::stop());
        }
        if (arg == "--help" || arg == "-h") && args.next().is_none() {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        eprintln!("parchmentd: unexpected arguments\n\n{HELP}");
        return ExitCode::from(2);
    }
    finish(parchment_sync::run_daemon())
}

fn finish(result: Result<(), impl std::fmt::Display>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("parchmentd: {error:#}");
            ExitCode::FAILURE
        }
    }
}
