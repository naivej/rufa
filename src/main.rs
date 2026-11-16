use std::{env, process::ExitCode};

const USAGE: &str = "Usage: rufa [--help | --version]";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);

    match (args.next().as_deref(), args.next()) {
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
