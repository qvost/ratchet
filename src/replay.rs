//! Replay one trace without compiling a corpus or invoking the search.
use crate::error::{Problem, Result};
use crate::model::{Access, Manifest, Process, Version};
use crate::simulation::Witness;
use serde_json::Value;

pub fn extract(spec: Manifest, mut report: Value, boundary: bool) -> Result<(Manifest, Witness)> {
    let spec = if report["target"] == "bridge" {
        let (prepare, rollout) = spec.waves();
        if report["rollout"].is_null() {
            report = report["prepare"].take();
            prepare
        } else {
            report = report["rollout"].take();
            rollout
        }
    } else {
        spec
    };
    if report["stream"] != spec.stream {
        return Err(Problem::invalid(
            "report must be from check on the same stream",
        ));
    }
    let pointer = if boundary || report["counterexample"].is_null() {
        "/forward_plan/rollback_boundary/witness"
    } else {
        "/counterexample"
    };
    let data = report
        .pointer_mut(pointer)
        .filter(|v| !v.is_null())
        .ok_or_else(|| Problem::invalid("report has no matching counterexample"))?
        .take();
    let witness = serde_path_to_error::deserialize(data)
        .map_err(|e| Problem::invalid(format!("invalid counterexample: {e}")))?;
    Ok((spec, witness))
}

fn process<'a>(spec: &'a Manifest, name: &str) -> Result<&'a Process> {
    spec.processes
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| Problem::invalid(format!("unknown process {name:?}")))
}

pub fn verify(spec: &Manifest, witness: &Witness) -> Result<()> {
    if witness.length != witness.operations.len() + witness.changes.len()
        || witness.operations.is_empty()
    {
        return Err(Problem::invalid("inconsistent trace length"));
    }
    let mut row = match witness.retained_index {
        Some(index) => Some(
            spec.retained
                .get(index)
                .ok_or_else(|| Problem::invalid("missing retained record"))?,
        ),
        None => None,
    };
    let mut stack: Vec<&String> = vec![];
    let mut rolling_back = false;
    let mut stage = 0;
    for (index, op) in witness.operations.iter().enumerate() {
        if op.stage < stage || op.stage > witness.changes.len() {
            return Err(Problem::invalid("unexpected operation stage"));
        }
        for change in &witness.changes[stage..op.stage] {
            let p = process(spec, &change.process)?;
            match change.to {
                Version::New => {
                    if rolling_back
                        || stack.contains(&&p.name)
                        || !p.after.iter().all(|name| stack.contains(&name))
                    {
                        return Err(Problem::invalid(format!(
                            "cannot deploy {} at this stage",
                            p.name
                        )));
                    }
                    stack.push(&p.name);
                }
                Version::Old => {
                    rolling_back = true;
                    if stack.pop() != Some(&p.name) {
                        return Err(Problem::invalid(
                            "rollback must reverse the deployment order",
                        ));
                    }
                }
            }
        }
        stage = op.stage;
        let p = process(spec, &op.process)?;
        let installed = if stack.contains(&&p.name) {
            Version::New
        } else {
            Version::Old
        };
        if !p.access.contains(&op.action) || installed != op.codec {
            return Err(Problem::invalid(format!(
                "{} cannot perform operation {} at stage {stage}",
                p.name,
                index + 1
            )));
        }
        let schema = spec.schema(installed);
        let last = index + 1 == witness.operations.len();
        if last {
            if stage != witness.changes.len() || row != Some(&witness.input) || op.output.is_some()
            {
                return Err(Problem::invalid(
                    "final input or deployment history differs",
                ));
            }
            let fault = match op.action {
                Access::Read => schema.read(&witness.input).err(),
                Access::Rewrite => schema.rewrite(&witness.input).err(),
                Access::Write => {
                    return Err(Problem::invalid(
                        "a fresh write cannot be the failing operation",
                    ));
                }
            };
            return if fault.as_ref() == Some(&witness.fault) {
                Ok(())
            } else {
                Err(Problem {
                    verdict: "mismatch",
                    message: match fault {
                        Some(actual) => format!("expected {}, observed {actual}", witness.fault),
                        None => format!("{} no longer reproduces the recorded failure", p.name),
                    },
                })
            };
        }
        let output = op
            .output
            .as_ref()
            .ok_or_else(|| Problem::invalid("missing operation output"))?;
        match (op.action, row) {
            (Access::Write, None) if schema.can_emit(output) => (),
            (Access::Rewrite, Some(before)) if schema.rewrite(before).as_ref() == Ok(output) => (),
            _ => {
                return Err(Problem::invalid(format!(
                    "cannot reproduce operation {}",
                    index + 1
                )));
            }
        }
        row = Some(output);
    }
    Err(Problem::invalid("missing failure"))
}
