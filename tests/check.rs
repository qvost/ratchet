use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn example(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(format!("examples/{name}.json")).unwrap()).unwrap()
}

fn check(spec: &Value, options: &[&str], code: i32) -> Value {
    cli(spec, &["check", "-"], options, code)
}

fn cli(input: &Value, args: &[&str], options: &[&str], code: i32) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ratchet"))
        .args(args)
        .arg("--json")
        .args(options)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(
        result.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn replay_validates_the_trace_against_the_manifest() {
    let report = check(&example("telemetry"), &[], 1);
    let args = &["replay", "examples/telemetry.json", "-"];
    assert_eq!(cli(&report, args, &[], 0)["verdict"], "reproduced");
    let forward = check(&example("telemetry"), &["--rollback", "none"], 0);
    assert_eq!(
        cli(&forward, args, &["--boundary"], 0)["verdict"],
        "reproduced"
    );
    for (path, changed) in [
        ("/counterexample/operations/0/output/battery", json!(0)),
        ("/counterexample/operations/1/stage", json!(1)),
        ("/counterexample/operations/1/process", json!("dashboard")),
        ("/counterexample/changes/2/process", json!("compactor")),
        ("/counterexample/length", json!(3)),
        ("/counterexample/input/wakeups", json!(10)),
    ] {
        let mut bad = report.clone();
        *bad.pointer_mut(path).unwrap() = changed;
        assert_eq!(cli(&bad, args, &[], 2)["verdict"], "invalid");
    }
    let mut changed = report;
    changed["counterexample"]["fault"]["fields"] = json!(["battery"]);
    assert_eq!(cli(&changed, args, &[], 1)["verdict"], "mismatch");
}

#[test]
fn replay_selects_the_failing_wave_and_requires_a_failure() {
    let report = check(&example("blocked"), &["--rollback", "bridge"], 1);
    let result = cli(&report, &["replay", "examples/blocked.json", "-"], &[], 0);
    assert_eq!(
        result["counterexample"],
        report["rollout"]["counterexample"]
    );
    let safe = check(&example("safe"), &[], 0);
    assert_eq!(
        cli(&safe, &["replay", "examples/safe.json", "-"], &[], 2)["verdict"],
        "invalid"
    );
}

#[test]
fn optional_fields_are_enumerated_and_dependencies_are_respected() {
    let report = check(&example("safe"), &[], 0);
    assert_eq!(report["verdict"], "bounded_safe");
    assert_eq!(report["record_universe"], 7); // two IDs times three express choices, plus one retained
    let plan = &report["forward_plan"];
    assert_eq!(plan["stages"][0]["process"], "billing");
    assert_eq!(plan["stages"][1]["reachable_records"], 7);
    assert_eq!(plan["rollback_boundary"], Value::Null);
}

#[test]
fn rollback_replays_the_first_irreversible_write_even_after_the_writer_is_gone() {
    let spec = example("telemetry");
    let report = check(&spec, &[], 1);
    assert_eq!(report["failure_phase"], "rollback");
    let plan = &report["forward_plan"];
    assert_eq!(plan["stages"][0]["process"], "compactor");
    assert_eq!(plan["stages"][2]["rollback_safe"], false);
    assert_eq!(plan["rollback_boundary"]["last_safe_stage"], 1);
    assert_eq!(plan["rollback_boundary"]["records_at_risk"], 1);
    assert_eq!(plan["rollback_boundary"]["reachable_records"], 3);
    assert_eq!(plan["rollback_boundary"]["writes_to_failure"], 1);
    let witness = &report["counterexample"];
    assert_eq!(witness["length"], 6);
    assert_eq!(witness["operations"][0]["stage"], 2);
    assert_eq!(witness["operations"][1]["stage"], 4);
    assert_eq!(witness["operations"][0]["output"], witness["input"]);
    assert_eq!(witness["fault"]["fields"], json!(["battery", "wakeups"]));
    let forward = check(&spec, &["--rollback", "none"], 0);
    assert_eq!(forward["forward_plan"], *plan);
    assert_eq!(forward["target"], "none");
}

#[test]
fn exposure_deduplicates_writes_and_ignores_absent_optional_fields() {
    let mut spec = example("telemetry");
    for field in ["battery", "wakeups"] {
        spec["new"]["fields"][field]["write"] = json!("maybe");
    }
    let report = check(&spec, &[], 1);
    let boundary = &report["forward_plan"]["rollback_boundary"];
    assert_eq!(boundary["reachable_records"], 5);
    assert_eq!(boundary["records_at_risk"], 3);
}

#[test]
fn read_only_processes_do_not_discard_unrecognized_keys() {
    let mut spec = example("telemetry");
    spec["processes"][1]["access"] = json!(["read"]);
    check(&spec, &[], 0);
    spec["old"]["unknown"] = json!("reject");
    let report = check(&spec, &[], 1);
    assert_eq!(report["failure_phase"], "rollback");
    assert_eq!(report["counterexample"]["fault"]["reason"], "unknown field");
}

#[test]
fn removing_a_dependency_unlocks_a_reader_first_upgrade() {
    let mut spec = example("blocked");
    let report = check(&spec, &[], 1);
    assert_eq!(report["failure_phase"], "upgrade");
    assert!(report["forward_plan"].is_null());
    assert_eq!(report["counterexample"]["length"], 3);
    assert_eq!(
        report["counterexample"]["input"],
        json!({"status":"paused"})
    );
    spec["processes"][1]["after"] = json!([]);
    let report = check(&spec, &["--rollback", "none"], 0);
    assert_eq!(report["forward_plan"]["stages"][0]["process"], "worker");
    assert_eq!(check(&spec, &[], 1)["failure_phase"], "rollback");
}

#[test]
fn baseline_fault_precedes_new_deployments() {
    let mut spec = example("safe");
    spec["retained"] = json!([{"id":12},{}]);
    let report = check(&spec, &[], 1);
    assert_eq!(report["failure_phase"], "baseline");
    assert_eq!(report["counterexample"]["retained_index"], 1);
    assert_eq!(report["counterexample"]["length"], 1);
}

#[test]
fn an_old_retained_record_can_block_a_new_reader_without_any_writer() {
    let mut spec = example("safe");
    spec["processes"] = json!([{"name":"report","access":["read"]}]);
    spec["new"]["fields"]["id"]["accept"] = json!([1, 2]);
    let report = check(&spec, &[], 1);
    assert_eq!(report["record_universe"], 1);
    assert_eq!(report["counterexample"]["length"], 2);
    assert_eq!(report["counterexample"]["retained_index"], 0);
}

#[test]
fn rewrite_defaults_create_reachable_data_without_a_fresh_write() {
    let mut spec = example("telemetry");
    spec["processes"] = json!([{"name":"compactor","access":["rewrite"]}]);
    spec["new"]["fields"]["wakeups"]["default"] = json!(0);
    let report = check(&spec, &[], 1);
    let witness = &report["counterexample"];
    assert_eq!(witness["retained_index"], 0);
    assert_eq!(witness["operations"][0]["action"], "rewrite");
    assert_eq!(witness["operations"][0]["output"]["wakeups"], 0);
    assert_eq!(witness["fault"]["fields"], json!(["wakeups"]));
}

#[test]
fn rollback_can_fail_only_during_a_mixed_stage_on_the_way_back() {
    let mut spec = example("safe");
    spec["old"]["fields"]["flag"] =
        json!({"type":"integer","optional":true,"emit":[1],"default":2});
    spec["new"]["fields"]["flag"] =
        json!({"type":"integer","optional":true,"write":"never","accept":[1]});
    spec["retained"] = json!([]);
    spec["processes"] = json!([
        {"name":"billing","access":["read"]},
        {"name":"compactor","access":["rewrite"],"after":["billing"]},
        {"name":"producer","access":["write"],"after":["compactor"]}
    ]);
    let report = check(&spec, &[], 1);
    let witness = &report["counterexample"];
    assert_eq!(report["failure_phase"], "rollback");
    assert_eq!(witness["operations"][1]["codec"], "old");
    assert_eq!(witness["operations"][1]["output"]["flag"], 2);
    let boundary = &report["forward_plan"]["rollback_boundary"];
    assert_eq!(boundary["records_at_risk"], 6);
    assert_eq!(boundary["reachable_records"], 8);
    assert_eq!(witness["operations"][2]["codec"], "new");
    // A different order leaves no new reader when the old compactor returns.
    spec["processes"][1]["after"] = json!([]);
    let alternate = check(&spec, &[], 0);
    assert_eq!(
        alternate["forward_plan"]["stages"][0]["process"],
        "compactor"
    );
}

#[test]
fn shortest_rollback_can_differ_from_the_first_forward_plan() {
    let mut spec = example("telemetry");
    spec["processes"].as_array_mut().unwrap().rotate_right(1);
    let report = check(&spec, &[], 1);
    assert_eq!(
        report["forward_plan"]["rollback_boundary"]["witness"]["length"],
        7
    );
    assert_eq!(report["counterexample"]["length"], 6);
    assert_eq!(
        report["counterexample"]["changes"][0]["process"],
        "compactor"
    );
}

#[test]
fn bounds_never_turn_partial_exploration_into_success() {
    for flag in ["--max-records", "--max-stages"] {
        let report = check(&example("safe"), &[flag, "2"], 3);
        assert_eq!(report["verdict"], "inconclusive");
        assert!(report["message"].as_str().unwrap().contains(flag));
    }
    let mut spec = example("safe");
    spec["format"] = json!(2);
    assert_eq!(check(&spec, &[], 3)["verdict"], "unsupported");
}
