use crate::codec::Fault;
use crate::model::{Access, Manifest, Version};
use crate::planner::{Report, Target};
use crate::simulation::Witness;
use std::fmt::Write;

pub fn trace(text: &mut String, spec: &Manifest, witness: &Witness) {
    writeln!(text, "\nCounterexample ({} steps)", witness.length).unwrap();
    if let Some(index) = witness.retained_index {
        writeln!(
            text,
            "  retained[{index}] {}",
            serde_json::json!(spec.retained[index])
        )
        .unwrap();
    }
    for stage in 0..=witness.changes.len() {
        if stage > 0 {
            let change = &witness.changes[stage - 1];
            let action = if change.to == Version::New {
                "deploy"
            } else {
                "roll back"
            };
            writeln!(
                text,
                "  {action} {} to {}",
                change.process,
                spec.schema(change.to).label
            )
            .unwrap();
        }
        for op in witness.operations.iter().filter(|op| op.stage == stage) {
            let action = match op.action {
                Access::Read => "reads",
                Access::Write => "writes",
                Access::Rewrite => "rewrites",
            };
            writeln!(
                text,
                "  {}@{} {action} {}",
                op.process,
                spec.schema(op.codec).label,
                serde_json::json!(op.output.as_ref().unwrap_or(&witness.input))
            )
            .unwrap();
        }
    }
    writeln!(text, "  {}", witness.fault).unwrap();
    if let Fault::FieldLoss { output, .. } = &witness.fault {
        writeln!(text, "  result {}", serde_json::json!(output)).unwrap();
    }
}

pub fn report(spec: &Manifest, report: &Report) -> String {
    let target = match report.target {
        Target::Old => "including rollback",
        Target::None => "forward only",
    };
    let mut text = format!(
        "{}  {} -> {}  ({target})\n",
        spec.stream, spec.old.label, spec.new.label
    );
    if let Some(phase) = report.failure_phase {
        writeln!(text, "Unsafe during {phase}").unwrap();
    } else {
        writeln!(text, "Safe within the declared model").unwrap();
    }
    if let Some(plan) = &report.forward_plan {
        writeln!(text, "\nForward order").unwrap();
        for (stage, step) in plan.stages.iter().enumerate() {
            writeln!(
                text,
                "  {}. {}   {} reachable records",
                stage + 1,
                step.process,
                step.reachable_records
            )
            .unwrap();
        }
        if let Some(b) = &plan.rollback_boundary {
            writeln!(
                text,
                "Rollback can fail at stage {}. Last reversible stage {}.",
                b.first_unsafe_stage, b.last_safe_stage
            )
            .unwrap();
            writeln!(
                text,
                "Records at risk on rollback: {} of {} distinct reachable records.",
                b.records_at_risk, b.reachable_records
            )
            .unwrap();
            trace(&mut text, spec, &b.witness);
            if let Some(witness) = &report.counterexample
                && witness.length < b.witness.length
            {
                writeln!(
                    text,
                    "\nShortest failing rollback across forward-safe prefixes"
                )
                .unwrap();
                trace(&mut text, spec, witness);
            }
        } else {
            writeln!(text, "Rollback in reverse order at any stage.").unwrap();
        }
    } else if let Some(witness) = &report.counterexample {
        trace(&mut text, spec, witness);
    }
    write!(
        text,
        "\n{} distinct records, {} stage evaluations, {} record checks",
        report.record_universe, report.stage_evaluations, report.record_checks
    )
    .unwrap();
    text
}
