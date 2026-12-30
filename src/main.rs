mod codec;
mod error;
mod input;
mod model;

use clap::{Parser, Subcommand};
use error::{Problem, Result};
use model::{Manifest, Record, Version};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Print one JSON result on stdout.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Decode and rewrite one record. Use - for stdin.
    Probe {
        manifest: PathBuf,
        record: PathBuf,
        #[arg(long, value_enum)]
        codec: Version,
        /// Check only whether the reader accepts this record.
        #[arg(long)]
        read_only: bool,
    },
}

fn run(command: Command) -> Result<(u8, Value, String)> {
    match command {
        Command::Probe {
            manifest,
            record,
            codec,
            read_only,
        } => {
            let spec: Manifest = input::load(&manifest)?;
            spec.validate()?;
            let input: Record = input::load(&record)?;
            let schema = spec.schema(codec);
            let outcome = if read_only {
                schema.read(&input).map(|()| None)
            } else {
                schema.rewrite(&input).map(Some)
            };
            match outcome {
                Ok(output) => {
                    let text = output
                        .as_ref()
                        .map_or_else(|| "accepted".to_owned(), |record| json!(record).to_string());
                    Ok((
                        0,
                        json!({"verdict":"accepted","codec":codec,"output":output}),
                        text,
                    ))
                }
                Err(fault) => Ok((
                    1,
                    json!({"verdict":"unsafe","codec":codec,"input":input,"fault":fault}),
                    format!("{}: {fault}", schema.label),
                )),
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli.command) {
        Ok((code, data, text)) => {
            if cli.json {
                println!("{data}");
            } else {
                println!("{text}");
            }
            code.into()
        }
        Err(problem) => {
            let Problem {
                verdict,
                ref message,
            } = problem;
            if cli.json {
                println!("{}", json!(problem));
            } else {
                eprintln!("{verdict}: {message}");
            }
            if verdict == "unsupported" {
                3.into()
            } else {
                2.into()
            }
        }
    }
}
