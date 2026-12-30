mod codec;
mod corpus;
mod display;
mod error;
mod generate;
mod input;
mod model;
#[cfg(test)]
mod oracle;
mod planner;
mod replay;
mod simulation;

use clap::{Parser, Subcommand, ValueEnum};
use error::{Problem, Result};
use model::{Manifest, Record, Version};
use planner::Target;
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

#[derive(Clone, Copy, ValueEnum)]
enum Rollback {
    /// Return to the original codec.
    Old,
    /// Prepare an adapter first, then roll back only to the adapter.
    Bridge,
    /// Report rollback hazards but require only a forward plan.
    None,
}

#[derive(Subcommand)]
enum Command {
    /// Reproduce a failure saved by check --json without re-running the search.
    Replay {
        manifest: PathBuf,
        report: PathBuf,
        /// Use the rollback boundary of the displayed plan.
        #[arg(long)]
        boundary: bool,
    },
    /// Generate an old-compatible adapter, two rollout manifests and codec tests.
    Generate {
        manifest: PathBuf,
        /// A new directory to create under an existing parent.
        #[arg(long)]
        out: PathBuf,
        #[arg(long,default_value_t=4096,value_parser=clap::value_parser!(u32).range(1..=65536))]
        max_records: u32,
    },
    /// Find a staged upgrade and test rollback after each step.
    Check {
        manifest: PathBuf,
        /// Choose a rollback target.
        #[arg(long, value_enum, default_value = "old")]
        rollback: Rollback,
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
        Command::Replay {
            manifest,
            report,
            boundary,
        } => {
            let spec: Manifest = input::load(&manifest)?;
            spec.validate()?;
            let (spec, witness) = replay::extract(spec, input::report(&report)?, boundary)?;
            replay::verify(&spec, &witness)?;
            let mut text = String::from("Reproduced the recorded failure");
            display::trace(&mut text, &spec, &witness);
            Ok((
                0,
                json!({"verdict":"reproduced","counterexample":witness}),
                text.trim_end().to_owned(),
            ))
        }
        Command::Generate {
            manifest,
            out,
            max_records,
        } => {
            let spec: Manifest = input::load(&manifest)?;
            spec.validate()?;
            let cases = generate::generate(&spec, &out, max_records as usize)?;
            Ok((
                0,
                json!({"verdict":"generated","cases":cases,"directory":out.display().to_string()}),
                format!(
                    "Generated {cases} cases in {}. Run test_codecs.py and check both manifests before deploying.",
                    out.display()
                ),
            ))
        }
        Command::Check {
            manifest,
            rollback,
            max_records,
            max_stages,
        } => {
            let spec: Manifest = input::load(&manifest)?;
            spec.validate()?;
            let check = |spec: &Manifest, target| {
                planner::check(spec, target, max_records as usize, max_stages as usize)
            };
            let target = match rollback {
                Rollback::Old => Target::Old,
                Rollback::None => Target::None,
                Rollback::Bridge => {
                    let (prepare, rollout) = spec.waves();
                    let first = check(&prepare, Target::Old)?;
                    let mut text =
                        format!("Prepare the adapter\n{}", display::report(&prepare, &first));
                    let second = if first.failure_phase.is_none() {
                        let result = check(&rollout, Target::Old)?;
                        text.push_str(&format!(
                            "\n\nRoll out with rollback to {} only\n{}",
                            rollout.old.label,
                            display::report(&rollout, &result)
                        ));
                        Some(result)
                    } else {
                        None
                    };
                    let verdict = second.as_ref().unwrap_or(&first).verdict;
                    return Ok((
                        u8::from(verdict == "unsafe"),
                        json!({"verdict":verdict,"target":"bridge","prepare":first,"rollout":second}),
                        text,
                    ));
                }
            };
            let result = check(&spec, target)?;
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
            match verdict {
                "unsupported" | "inconclusive" => 3.into(),
                "mismatch" => 1.into(),
                _ => 2.into(),
            }
        }
    }
}
