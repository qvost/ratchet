use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn probe(manifest: &str, record: &str, options: &[&str], stdin: &str, code: i32) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ratchet"))
        .args(["probe", manifest, record, "--json"])
        .args(options)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

const MANIFEST: &str = "examples/telemetry.json";
const SNAPSHOT: &str = "examples/snapshot.json";
const OLD: &[&str] = &["--codec", "old"];

#[test]
fn the_reader_succeeds_but_the_writer_drops_both_fields() {
    assert_eq!(
        probe(
            MANIFEST,
            SNAPSHOT,
            &["--codec", "old", "--read-only"],
            "",
            0
        )["verdict"],
        "accepted"
    );
    let loss = probe(MANIFEST, SNAPSHOT, OLD, "", 1);
    assert_eq!(
        loss["fault"],
        json!({"kind":"field_loss","fields":["battery","wakeups"],"output":{"format":1,"sensor":"hall"}})
    );
    assert_eq!(
        probe(MANIFEST, SNAPSHOT, &["--codec", "new"], "", 0)["output"],
        loss["input"]
    );
}

#[test]
fn decoding_distinguishes_missing_wrong_type_and_disallowed_values() {
    for (record, field) in [
        (r#"{"format":1}"#, "sensor"),
        (r#"{"format":true,"sensor":"hall"}"#, "format"),
        (r#"{"format":2,"sensor":"hall"}"#, "format"),
    ] {
        let fault = &probe(MANIFEST, "-", OLD, record, 1)["fault"];
        assert_eq!(fault["kind"], "decode");
        assert_eq!(fault["field"], field);
    }
}

#[test]
fn malformed_input_never_falls_back_to_a_lossy_parse() {
    for record in [
        r#"{"x":1,"x":2}"#,
        r#"{"x":null}"#,
        r#"{"x":1.0}"#,
        r#"{"x":9223372036854775808}"#,
        r#"{"x":{}}"#,
        r#"{}{}"#,
    ] {
        assert_eq!(probe(MANIFEST, "-", OLD, record, 2)["verdict"], "invalid");
    }
}

#[test]
fn validates_both_schemas_and_dependency_graph() {
    let original: Value = serde_json::from_str(include_str!("../examples/telemetry.json")).unwrap();
    let mut changed = original.clone();
    changed["new"]["fields"]["format"]["emit"] = json!([2]);
    assert_eq!(
        probe("-", SNAPSHOT, OLD, &changed.to_string(), 2)["verdict"],
        "invalid"
    );
    let mut changed = original.clone();
    changed["processes"][0]["after"] = json!(["compactor"]);
    changed["processes"][1]["after"] = json!(["collector"]);
    assert!(
        probe("-", SNAPSHOT, OLD, &changed.to_string(), 2)["message"]
            .as_str()
            .unwrap()
            .contains("cycle")
    );
    let mut changed = original;
    changed["old"]["fields"]["format"]["type"] = json!("float");
    assert_eq!(
        probe("-", SNAPSHOT, OLD, &changed.to_string(), 3)["verdict"],
        "unsupported"
    );
}
