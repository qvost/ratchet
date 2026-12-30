use crate::codec::Fault;
use crate::corpus::{Corpus, Id};
use crate::error::{Problem, Result};
use crate::model::{Access, Manifest, Record, Version};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::rc::Rc;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub process: String,
    pub to: Version,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// Number of deployment changes completed before this operation.
    pub stage: usize,
    pub process: String,
    pub codec: Version,
    pub action: Access,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Record>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub length: usize,
    pub changes: Vec<Change>,
    pub retained_index: Option<usize>,
    pub operations: Vec<Operation>,
    pub input: Record,
    pub fault: Fault,
}

impl Witness {
    pub fn keep_shortest(best: &mut Option<Self>, candidate: Self) {
        if best.as_ref().is_none_or(|w| candidate.length < w.length) {
            *best = Some(candidate);
        }
    }
}

#[derive(Clone, Copy)]
struct Actor {
    process: usize,
    codec: Version,
    action: Access,
}

#[derive(Clone, Default)]
struct History {
    retained_index: Option<usize>,
    operations: Vec<(usize, Actor, Id)>,
}

/// A path to each reachable record. Keeping just the shortest is sufficient
/// because a future action depends only on the record and installed codecs.
#[derive(Clone)]
pub struct State {
    histories: Vec<Option<Rc<History>>>,
    pub changes: Vec<Change>,
    pub installed: u16,
}

impl State {
    pub fn initial(corpus: &Corpus) -> Self {
        let mut histories = vec![None; corpus.records.len()];
        for (index, &id) in corpus.retained.iter().enumerate() {
            histories[id].get_or_insert_with(|| {
                Rc::new(History {
                    retained_index: Some(index),
                    operations: vec![],
                })
            });
        }
        Self {
            histories,
            changes: vec![],
            installed: 0,
        }
    }

    pub fn change(&mut self, spec: &Manifest, process: usize, to: Version) {
        match to {
            Version::Old => self.installed &= !(1 << process),
            Version::New => self.installed |= 1 << process,
        }
        self.changes.push(Change {
            process: spec.processes[process].name.clone(),
            to,
        });
    }

    pub fn count(&self) -> usize {
        self.histories.iter().flatten().count()
    }

    fn actors(&self, spec: &Manifest) -> Vec<Actor> {
        let mut actors = vec![];
        for (process, p) in spec.processes.iter().enumerate() {
            let codec = if self.installed & (1 << process) == 0 {
                Version::Old
            } else {
                Version::New
            };
            for &action in &p.access {
                // All processes on one release use the same codec.
                if !actors
                    .iter()
                    .any(|a: &Actor| a.codec == codec && a.action == action)
                {
                    actors.push(Actor {
                        process,
                        codec,
                        action,
                    });
                }
            }
        }
        actors
    }

    fn witness(&self, sim: &Simulation, id: Id, actor: Actor, fault: &Fault) -> Witness {
        let history = self.histories[id].as_ref().unwrap();
        let operation = |stage, a: Actor, output: Option<Id>| Operation {
            stage,
            process: sim.spec.processes[a.process].name.clone(),
            codec: a.codec,
            action: a.action,
            output: output.map(|row| (*sim.corpus.records[row]).clone()),
        };
        let mut operations: Vec<_> = history
            .operations
            .iter()
            .map(|&(stage, a, row)| operation(stage, a, Some(row)))
            .collect();
        operations.push(operation(self.changes.len(), actor, None));
        Witness {
            length: self.changes.len() + operations.len(),
            changes: self.changes.clone(),
            retained_index: history.retained_index,
            operations,
            input: (*sim.corpus.records[id]).clone(),
            fault: fault.clone(),
        }
    }
}

pub struct Simulation<'a> {
    pub spec: &'a Manifest,
    pub corpus: &'a Corpus,
    pub max_stages: usize,
    pub stages: usize,
    pub checks: usize,
}

enum Effect<'a> {
    Unchanged,
    Rewritten(Id),
    Failure(&'a Fault),
}

impl<'a> Simulation<'a> {
    fn effect(&mut self, actor: Actor, id: Id) -> Result<Effect<'a>> {
        self.checks += 1;
        if self.checks > 10_000_000 {
            return Err(Problem::inconclusive(
                "exceeded 10 million record checks, narrow the writer domains or process order",
            ));
        }
        Ok(match &self.corpus.rewrites[actor.codec as usize][id] {
            Err(Fault::FieldLoss { .. }) if actor.action == Access::Read => Effect::Unchanged,
            Err(fault) => Effect::Failure(fault),
            Ok(next) if actor.action == Access::Rewrite && *next != id => Effect::Rewritten(*next),
            Ok(_) => Effect::Unchanged,
        })
    }

    /// Work backward from the end of a rollback. For each reverse stage,
    /// a row is at risk if it can fail here, survive to a later failure,
    /// or be rewritten into a row already marked at risk. Fresh writes do
    /// not depend on the starting record and cannot implicate that record.
    pub fn at_risk(&mut self, state: &State, order: &[usize]) -> Result<usize> {
        let mut bad = vec![false; self.corpus.records.len()];
        let mut cursor = State::initial(self.corpus);
        for &index in order {
            let mut predecessors = vec![Vec::new(); bad.len()];
            for actor in cursor
                .actors(self.spec)
                .into_iter()
                .filter(|a| a.action != Access::Write)
            {
                for (id, risky) in bad.iter_mut().enumerate() {
                    match self.effect(actor, id)? {
                        Effect::Failure(_) => *risky = true,
                        Effect::Rewritten(next) => predecessors[next].push(id),
                        Effect::Unchanged => (),
                    }
                }
            }
            let mut pending: Vec<_> = (0..bad.len()).filter(|&id| bad[id]).collect();
            while let Some(id) = pending.pop() {
                for &source in &predecessors[id] {
                    if !bad[source] {
                        bad[source] = true;
                        pending.push(source);
                    }
                }
            }
            cursor.change(self.spec, index, Version::New);
        }
        Ok(bad
            .into_iter()
            .zip(&state.histories)
            .filter(|(risky, path)| *risky && path.is_some())
            .count())
    }

    /// Explore a stage to a fixed point. A write starts a new history, a
    /// rewrite extends one, and doing nothing keeps every previous history.
    pub fn explore(&mut self, state: &mut State) -> Result<Option<Witness>> {
        if self.stages == self.max_stages {
            return Err(Problem::inconclusive(format!(
                "reached the limit of {} stage evaluations, increase --max-stages or constrain process order",
                self.max_stages
            )));
        }
        self.stages += 1;
        let stage = state.changes.len();
        let actors = state.actors(self.spec);
        for &a in actors.iter().filter(|a| a.action == Access::Write) {
            for &id in &self.corpus.writes[a.codec as usize] {
                let slot = &mut state.histories[id];
                if slot.as_ref().is_none_or(|h| h.operations.len() > 1) {
                    *slot = Some(Rc::new(History {
                        retained_index: None,
                        operations: vec![(stage, a, id)],
                    }));
                }
            }
        }
        let mut queue: BinaryHeap<_> = state
            .histories
            .iter()
            .enumerate()
            .filter_map(|(id, h)| h.as_ref().map(|h| Reverse((h.operations.len(), id))))
            .collect();
        let mut failure = None;
        while let Some(Reverse((length, id))) = queue.pop() {
            let history = Rc::clone(state.histories[id].as_ref().unwrap());
            if length != history.operations.len() {
                continue;
            }
            for &a in actors.iter().filter(|a| a.action != Access::Write) {
                match self.effect(a, id)? {
                    // The first fault is shortest at this stage. Other operations
                    // are optional, so finish the closure to minimize across stages.
                    Effect::Failure(fault) => {
                        failure.get_or_insert_with(|| state.witness(self, id, a, fault));
                    }
                    Effect::Rewritten(next)
                        if state.histories[next]
                            .as_ref()
                            .is_none_or(|h| h.operations.len() > length + 1) =>
                    {
                        let mut path = (*history).clone();
                        path.operations.push((stage, a, next));
                        state.histories[next] = Some(Rc::new(path));
                        queue.push(Reverse((length + 1, next)));
                    }
                    _ => (),
                }
            }
        }
        Ok(failure)
    }
}
