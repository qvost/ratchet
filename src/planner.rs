use crate::corpus::Corpus;
use crate::error::Result;
use crate::model::{Manifest, Version};
use crate::simulation::{Simulation, State, Witness};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Old,
    None,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stage {
    pub process: String,
    pub reachable_records: usize,
    pub rollback_safe: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Boundary {
    pub last_safe_stage: usize,
    pub first_unsafe_stage: usize,
    pub records_at_risk: usize,
    pub reachable_records: usize,
    pub writes_to_failure: usize,
    pub witness: Witness,
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub stages: Vec<Stage>,
    pub rollback_boundary: Option<Boundary>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub verdict: &'static str,
    pub stream: String,
    pub target: Target,
    pub failure_phase: Option<&'static str>,
    pub forward_plan: Option<Plan>,
    pub counterexample: Option<Witness>,
    pub record_universe: usize,
    pub stage_evaluations: usize,
    pub record_checks: usize,
}

struct Search<'a> {
    sim: Simulation<'a>,
    prerequisites: Vec<u16>,
    order: Vec<usize>,
    stages: Vec<Stage>,
    blocked: Option<Witness>,
}

impl Search<'_> {
    fn rollback(&mut self, state: &State) -> Result<Option<Witness>> {
        let mut reverse = state.clone();
        let mut best: Option<Witness> = None;
        for &index in self.order.iter().rev() {
            if best
                .as_ref()
                .is_some_and(|w| w.length <= reverse.changes.len() + 2)
            {
                break;
            }
            reverse.change(self.sim.spec, index, Version::Old);
            if let Some(fault) = self.sim.explore(&mut reverse)? {
                Witness::keep_shortest(&mut best, fault);
            }
        }
        Ok(best)
    }

    fn enabled(&self, state: &State, index: usize) -> bool {
        state.installed & (1 << index) == 0 && self.prerequisites[index] & !state.installed == 0
    }

    /// A later failure can use fewer data operations than the first blocked
    /// stage. Explore only prefixes that could beat the current witness.
    fn minimize(&mut self, state: &State, rollback: bool, best: &mut Witness) -> Result<()> {
        // Count the next deployment, the final operation and, for rollback,
        // at least one reversal. Without seeds there must also be a write.
        let lower = state.changes.len()
            + 2
            + usize::from(rollback)
            + usize::from(self.sim.spec.retained.is_empty());
        for i in 0..self.prerequisites.len() {
            if lower >= best.length {
                break;
            }
            if !self.enabled(state, i) {
                continue;
            }
            let mut next = state.clone();
            next.change(self.sim.spec, i, Version::New);
            let forward_fault = self.sim.explore(&mut next)?;
            // A rollback diagnosis must come from a forward-safe prefix.
            if rollback && forward_fault.is_some() {
                continue;
            }
            self.order.push(i);
            let candidate = if rollback {
                self.rollback(&next)?
            } else {
                forward_fault
            };
            if let Some(witness) = candidate
                && witness.length < best.length
            {
                *best = witness;
            }
            self.minimize(&next, rollback, best)?;
            self.order.pop();
        }
        Ok(())
    }

    /// A failed rollback also rules out all extensions of this prefix.
    /// We could deploy the extra processes and roll them back without I/O,
    /// then replay the same witness. This also lets us skip later boundary tests.
    fn visit(
        &mut self,
        state: &State,
        require_rollback: bool,
        boundary: Option<&Boundary>,
    ) -> Result<Option<Plan>> {
        if self.order.len() == self.prerequisites.len() {
            return Ok(Some(Plan {
                stages: self.stages.clone(),
                rollback_boundary: boundary.cloned(),
            }));
        }
        for i in 0..self.prerequisites.len() {
            if !self.enabled(state, i) {
                continue;
            }
            let mut next = state.clone();
            next.change(self.sim.spec, i, Version::New);
            if let Some(fault) = self.sim.explore(&mut next)? {
                Witness::keep_shortest(&mut self.blocked, fault);
                continue;
            }
            self.order.push(i);
            let mut crossed = None;
            if boundary.is_none()
                && let Some(witness) = self.rollback(&next)?
            {
                if require_rollback {
                    self.order.pop();
                    continue;
                }
                crossed = Some(Boundary {
                    last_safe_stage: self.order.len() - 1,
                    first_unsafe_stage: self.order.len(),
                    records_at_risk: self.sim.at_risk(&next, &self.order)?,
                    reachable_records: next.count(),
                    writes_to_failure: witness
                        .operations
                        .iter()
                        .filter(|op| op.output.is_some())
                        .count(),
                    witness,
                });
            }
            let boundary = boundary.or(crossed.as_ref());
            self.stages.push(Stage {
                process: self.sim.spec.processes[i].name.clone(),
                reachable_records: next.count(),
                rollback_safe: boundary.is_none(),
            });
            let result = self.visit(&next, require_rollback, boundary)?;
            self.order.pop();
            self.stages.pop();
            if result.is_some() {
                return Ok(result);
            }
        }
        Ok(None)
    }
}

pub fn check(
    spec: &Manifest,
    target: Target,
    max_records: usize,
    max_stages: usize,
) -> Result<Report> {
    let corpus = Corpus::compile(spec, max_records)?;
    let prerequisites = spec
        .processes
        .iter()
        .map(|p| {
            spec.processes
                .iter()
                .enumerate()
                .filter(|(_, q)| p.after.contains(&q.name))
                .fold(0, |mask, (i, _)| mask | (1 << i))
        })
        .collect();
    let mut search = Search {
        sim: Simulation {
            spec,
            corpus: &corpus,
            max_stages,
            stages: 0,
            checks: 0,
        },
        prerequisites,
        order: vec![],
        stages: vec![],
        blocked: None,
    };
    let mut state = State::initial(&corpus);
    let mut counterexample = search.sim.explore(&mut state)?;
    let mut failure_phase = counterexample.as_ref().map(|_| "baseline");
    let mut forward_plan = None;
    if counterexample.is_none() {
        if target == Target::Old {
            forward_plan = search.visit(&state, true, None)?;
        }
        if forward_plan.is_none() {
            // Separate forward-only feasibility from a failed rollback guarantee.
            forward_plan = search.visit(&state, false, None)?;
            if forward_plan.is_none() {
                counterexample = search.blocked.take();
                failure_phase = Some("upgrade");
            } else if target == Target::Old {
                failure_phase = Some("rollback");
                counterexample = forward_plan
                    .as_ref()
                    .and_then(|plan| plan.rollback_boundary.as_ref())
                    .map(|b| b.witness.clone());
            }
            if let Some(best) = counterexample.as_mut() {
                search.minimize(&state, failure_phase == Some("rollback"), best)?;
            }
        }
    }
    Ok(Report {
        verdict: if failure_phase.is_some() {
            "unsafe"
        } else {
            "bounded_safe"
        },
        stream: spec.stream.clone(),
        target,
        failure_phase,
        forward_plan,
        counterexample,
        record_universe: corpus.records.len(),
        stage_evaluations: search.sim.stages,
        record_checks: search.sim.checks,
    })
}
