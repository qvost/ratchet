mod codec;
mod corpus;
mod display;
mod error;
mod input;
mod model;
mod planner;
mod simulation;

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
    /// Find a staged upgrade and test rollback after each step.
    Check {
        manifest: PathBuf,
        /// Require reverse-order rollback, or check only the forward rollout.
        #[arg(long, value_enum, default_value = "old")]
        rollback: planner::Target,
        /// Maximum number of distinct records in the compiled model.
        #[arg(long,default_value_t=4096,value_parser=clap::value_parser!(u32).range(1..=65536))]
        max_records: u32,
        /// Maximum number of forward and reverse stage evaluations.
        #[arg(long,default_value_t=20000,value_parser=clap::value_parser!(u32).range(1..=1000000))]
        max_stages: u32,
    },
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
        Command::Check {
            manifest,
            rollback,
            max_records,
            max_stages,
        } => {
            let spec: Manifest = input::load(&manifest)?;
            spec.validate()?;
            let result =
                planner::check(&spec, rollback, max_records as usize, max_stages as usize)?;
            Ok((
                u8::from(result.failure_phase.is_some()),
                json!(result),
                display::report(&spec, &result),
            ))
        }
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
            if matches!(verdict, "unsupported" | "inconclusive") {
                3.into()
            } else {
                2.into()
            }
        }
    }
}
