use std::{env, process::ExitCode};

mod differential;
#[cfg(feature = "mcp-preview")]
mod mcp;
#[cfg(all(feature = "mcp-preview", unix))]
mod unix_files;

#[cfg(feature = "mcp-preview")]
const ESI_OPTIONS: &str = "\n       rufa setup-offline [--help]  Prepare managed saves with ordinary Pyfa closed.\n       rufa setup-live [--refresh] [--help]  Prepare a private managed desktop.\n       Omit --eve-db to auto-detect eve.db beside rufa or in app/eve.db (drop rufa into your Pyfa folder).\n       Built-in EVE SSO (remembered read-only slot \"default\" + one-time fitting push) is enabled by default.\n       Optional ESI flags: --no-esi, --esi-session-only, --no-esi-push, --esi-registration PATH, --esi-remember SLOT, --esi-push-on-demand, --esi-review-minutes N, --esi-push-minutes N, and --esi-check-on-start last.";
#[cfg(not(feature = "mcp-preview"))]
const ESI_OPTIONS: &str = "";

const USAGE: &str = "Usage: rufa [--help | --version]\n       rufa differential --eve-db PATH --manifest PATH --inputs PATH --expected PATH (--all | --case ID [--case ID ...]) [--engine native|refine|refine-local|refine-catalog] [--metric FIELD ...]\n       rufa mcp [--eve-db PATH] [--offline-profile PATH --offline-backup PATH | --live-registration PATH --registration-sha256 HASH] [ESI flags] (mcp-preview feature, enabled by default)";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);

    let command = args.next();
    #[cfg(feature = "mcp-preview")]
    if let Some(mode @ ("setup-live" | "setup-offline")) =
        command.as_deref().and_then(std::ffi::OsStr::to_str)
    {
        return rufa::preview::setup::run(mode, args);
    }
    #[cfg(feature = "mcp-preview")]
    if command.as_deref() == Some(std::ffi::OsStr::new("inspect-profile-generation")) {
        let (Some(profile), None) = (args.next(), args.next()) else {
            return ExitCode::from(2);
        };
        return match rufa::preview::inspect_profile_generation(&std::path::PathBuf::from(profile)) {
            Ok(value) => {
                println!("{value}");
                ExitCode::SUCCESS
            }
            Err(issue) => {
                eprintln!("{}: {}", issue.code, issue.detail);
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(feature = "mcp-preview")]
    if command.as_deref() == Some(std::ffi::OsStr::new("verify-live-install")) {
        let (Some(path), None) = (args.next(), args.next()) else {
            return ExitCode::from(2);
        };
        return match rufa::preview::verify_live_install(&std::path::PathBuf::from(path)) {
            Ok(()) => {
                println!("present_vexor_copy");
                ExitCode::SUCCESS
            }
            Err(issue) => {
                eprintln!("{}: {}", issue.code, issue.detail);
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(feature = "mcp-preview")]
    if command.as_deref() == Some(std::ffi::OsStr::new("verify-offline-save")) {
        return verify_offline_save(args);
    }
    #[cfg(feature = "mcp-preview")]
    if command.as_deref().is_some_and(|command| command == "mcp") {
        return match mcp::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    if command
        .as_deref()
        .is_some_and(|command| command == "differential")
    {
        return match differential::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    match (command.as_deref(), args.next()) {
        (None, None) => println!("{USAGE}{ESI_OPTIONS}"),
        (Some(flag), None) if flag == "-h" || flag == "--help" => {
            println!("{USAGE}{ESI_OPTIONS}")
        }
        (Some(flag), None) if flag == "-V" || flag == "--version" => {
            println!("rufa {}", rufa::VERSION);
        }
        _ => {
            eprintln!("Invalid arguments.\n{USAGE}{ESI_OPTIONS}");
            return ExitCode::from(2);
        }
    }

    ExitCode::SUCCESS
}

#[cfg(feature = "mcp-preview")]
fn verify_offline_save(mut args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    use std::{ffi::OsStr, path::PathBuf};
    let (Some(profile_flag), Some(profile), Some(operation_flag), Some(operation_id), None) = (
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) else {
        eprintln!("Usage: rufa verify-offline-save --profile PATH --operation-id ID");
        return ExitCode::from(2);
    };
    if profile_flag != OsStr::new("--profile") || operation_flag != OsStr::new("--operation-id") {
        eprintln!("Usage: rufa verify-offline-save --profile PATH --operation-id ID");
        return ExitCode::from(2);
    }
    let Some(operation_id) = operation_id.to_str() else {
        eprintln!("The operation ID must be UTF-8.");
        return ExitCode::from(2);
    };
    match rufa::preview::verify_offline_save_scoped(&PathBuf::from(profile), operation_id) {
        Ok(receipt) => match serde_json::to_string(&receipt) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Err(issue) => {
            eprintln!("{}: {}", issue.code, issue.detail);
            ExitCode::FAILURE
        }
    }
}
