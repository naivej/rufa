use std::{env, process::ExitCode};

mod differential;
#[cfg(feature = "mcp-preview")]
mod mcp;

const USAGE: &str = "Usage: rufa [--help | --version]\n       rufa differential --eve-db PATH --manifest PATH --inputs PATH --expected PATH (--all | --case ID [--case ID ...]) [--engine native|refine|refine-local|refine-catalog] [--metric FIELD ...]\n       rufa mcp --eve-db PATH (requires mcp-preview)";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);

    let command = args.next();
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
        (None, None) => println!("{USAGE}"),
        (Some(flag), None) if flag == "-h" || flag == "--help" => println!("{USAGE}"),
        (Some(flag), None) if flag == "-V" || flag == "--version" => {
            println!("rufa {}", rufa::VERSION);
        }
        _ => {
            eprintln!("Invalid arguments.\n{USAGE}");
            return ExitCode::from(2);
        }
    }

    ExitCode::SUCCESS
}
