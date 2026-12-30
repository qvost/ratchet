//! Slow, independent oracle for small deployments. Follow one concrete record
//! and one operation at a time, including a choice to advance with no traffic.
use crate::model::{Access, Manifest, Record, Version};
use crate::planner::{self, Target};
use serde_json::json;
use std::collections::{BTreeSet, VecDeque};

fn shortest(spec: &Manifest, writes: &[Record; 2], masks: &[u8]) -> Option<usize> {
    let mut queue = VecDeque::from([(0, None, 0)]);
    for row in &spec.retained {
        queue.push_back((0, Some(row.clone()), 0));
    }
    let mut seen = BTreeSet::new();
    while let Some((stage, record, cost)) = queue.pop_front() {
        if !seen.insert((stage, record.clone())) {
            continue;
        }
        if stage + 1 < masks.len() {
            queue.push_back((stage + 1, record.clone(), cost + 1));
        }
        for (i, p) in spec.processes.iter().enumerate() {
            let version = if masks[stage] & (1 << i) == 0 {
                Version::Old
            } else {
                Version::New
            };
            for mode in &p.access {
                match (mode, &record) {
                    (Access::Write, _) => {
                        queue.push_back((stage, Some(writes[version as usize].clone()), cost + 1))
                    }
                    (Access::Read, Some(row)) if spec.schema(version).read(row).is_err() => {
                        return Some(cost + 1);
                    }
                    (Access::Rewrite, Some(row)) => match spec.schema(version).rewrite(row) {
                        Ok(next) => queue.push_back((stage, Some(next), cost + 1)),
                        Err(_) => return Some(cost + 1),
                    },
                    _ => (),
                }
            }
        }
    }
    None
}

fn compare(spec: &Manifest, writes: &[Record; 2]) {
    let result = planner::check(spec, Target::Old, 100, 10000).unwrap();
    let mut forward = vec![];
    let mut reverse = vec![];
    let mut can_upgrade = false;
    let mut can_rollback = false;
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut masks = vec![0];
        let mut reversible = true;
        for process in order {
            masks.push(masks.last().unwrap() | (1 << process));
            if shortest(spec, writes, &masks).is_none() {
                let mut cycle = masks.clone();
                cycle.extend(masks.iter().rev().skip(1));
                if let Some(length) = shortest(spec, writes, &cycle) {
                    reverse.push(length);
                    reversible = false;
                }
            }
        }
        if let Some(length) = shortest(spec, writes, &masks) {
            forward.push(length);
        } else {
            can_upgrade = true;
            can_rollback |= reversible;
        }
    }
    let expected = if !can_upgrade {
        forward.iter().min().copied()
    } else if !can_rollback {
        reverse.iter().min().copied()
    } else {
        None
    };
    assert_eq!(result.forward_plan.is_some(), can_upgrade, "{spec:?}");
    assert_eq!(result.verdict == "bounded_safe", can_rollback, "{spec:?}");
    assert_eq!(
        result.counterexample.map(|w| w.length),
        expected,
        "{spec:?}"
    );
}

#[test]
fn planner_agrees_with_explicit_breadth_first_search() {
    let policies = ["preserve", "drop", "reject"];
    for old in policies {
        for new in policies {
            for retained in [json!([]), json!([{"id":2}])] {
                for write in ["always", "never"] {
                    for default in [false, true] {
                        for mode in ["read", "rewrite"] {
                            let mut field = json!({"type":"boolean","optional":true,"write":write});
                            if write == "always" {
                                field["emit"] = json!([true]);
                            }
                            if default {
                                field["default"] = json!(false);
                            }
                            let schema = json!({"type":"integer","emit":[1]});
                            let spec: Manifest = serde_json::from_value(json!({
                                "format":1,"stream":"oracle","retained":retained,
                                "old":{"label":"old","unknown":old,"fields":{"id":schema}},
                                "new":{"label":"new","unknown":new,"fields":{"id":schema,"x":field}},
                                "processes":[{"name":"writer","access":["write"]},{"name":"reader","access":[mode]},{"name":"other","access":["read"]}]
                            })).unwrap();
                            spec.validate().unwrap();
                            let fresh = if write == "always" {
                                json!({"id":1,"x":true})
                            } else {
                                json!({"id":1})
                            };
                            compare(
                                &spec,
                                &serde_json::from_value(json!([{"id":1},fresh])).unwrap(),
                            );
                        }
                    }
                }
            }
        }
    }
}
