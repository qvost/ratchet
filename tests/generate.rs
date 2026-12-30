use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new(label: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-{label}-{}", std::process::id()));
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn generate(&self, manifest: &str, code: i32) -> Value {
        let result = Command::new(env!("CARGO_BIN_EXE_ratchet"))
            .args(["generate", manifest, "--json", "--out"])
            .arg(self.0.join("bundle"))
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn python(&self, args: &[&str]) -> Output {
        Command::new("python3")
            .current_dir(self.0.join("bundle"))
            .arg("-B")
            .args(args)
            .output()
            .expect("Python 3 is required to exercise generated adapters")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn generated_codecs_match_the_model_and_detect_drift() {
    let dir = Sandbox::new("telemetry");
    let report = dir.generate("examples/telemetry.json", 0);
    let run = dir.python(&["test_codecs.py"]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).unwrap().trim(),
        format!(
            "{} codec checks passed",
            report["cases"].as_u64().unwrap() * 9
        )
    );
    let edit = dir.python(&["-c",r#"
import adapter, json
raw = '{"sensor":"hall","format":1,"battery":73,"wakeups":4}'
assert json.loads(adapter.rewrite('bridge',raw,{'sensor':'roof'})) == dict(json.loads(raw),sensor='roof')
for bad in ['{"format":1,"format":1,"sensor":"x"}', '{"format":true,"sensor":"x"}', '{"format":1,"sensor":"x","unknown":null}']:
    try:
        adapter.rewrite('bridge',bad)
    except ValueError:
        continue
    raise AssertionError(bad)
"#]);
    assert!(
        edit.status.success(),
        "{}",
        String::from_utf8_lossy(&edit.stderr)
    );
    let bundle = dir.0.join("bundle");
    fs::write(bundle.join("drift.py"),"from adapter import decode, write, rewrite as original\ndef rewrite(codec, wire):\n    return original('old' if codec == 'bridge' else codec, wire)\n").unwrap();
    let bad = dir.python(&["test_codecs.py", "drift.py"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("AssertionError: bridge"));
    assert_eq!(
        dir.generate("examples/telemetry.json", 2)["verdict"],
        "invalid"
    );
    assert!(bundle.join("drift.py").is_file());
}

#[test]
fn both_manifests_recheck_and_an_enum_change_stays_blocked() {
    for (name, code) in [("telemetry", 0), ("blocked", 1)] {
        let dir = Sandbox::new(&format!("waves-{name}"));
        let file = format!("examples/{name}.json");
        dir.generate(&file, 0);
        let result = Command::new(env!("CARGO_BIN_EXE_ratchet"))
            .args(["check", &file, "--rollback", "bridge", "--json"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(code));
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        for phase in ["prepare", "rollout"] {
            let rerun = Command::new(env!("CARGO_BIN_EXE_ratchet"))
                .args(["check", "--json"])
                .arg(dir.0.join(format!("bundle/{phase}.json")))
                .output()
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&rerun.stdout).unwrap(),
                report[phase]
            );
        }
    }
}

#[test]
fn escaped_values_defaults_and_absent_fields_work_in_python() {
    let dir = Sandbox::new("escaped");
    let path = dir.0.join("model.json");
    let mut spec: Value = serde_json::from_str(include_str!("../examples/safe.json")).unwrap();
    spec["new"]["fields"]["text"] =
        json!({"type":"string","optional":true,"emit":["'\"\n\\u🐾\u{0}"],"default":"\\t"});
    spec["old"]["fields"]["legacy"] =
        json!({"type":"integer","optional":true,"write":"never","default":i64::MIN});
    fs::write(&path, spec.to_string()).unwrap();
    dir.generate(path.to_str().unwrap(), 0);
    let result = dir.python(&["test_codecs.py"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

// A separate implementation using actual derived Serde codecs, independent
// of both the checker and the emitted Python serializers.
#[derive(Deserialize, Serialize)]
struct Legacy {
    format: i64,
    sensor: String,
}

#[derive(Deserialize, Serialize)]
struct Prepared {
    format: i64,
    sensor: String,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[test]
fn fixture_predicts_derived_serde_round_trips() {
    let dir = Sandbox::new("serde");
    dir.generate("examples/telemetry.json", 0);
    let fixtures = fs::read_to_string(dir.0.join("bundle/fixtures.jsonl")).unwrap();
    let mut lost = 0;
    for line in fixtures.lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let input = case["input"].clone();
        let legacy = serde_json::from_value::<Legacy>(input.clone())
            .ok()
            .filter(|p| p.format == 1);
        let prepared = serde_json::from_value::<Prepared>(input.clone())
            .ok()
            .filter(|p| p.format == 1);
        assert_eq!(json!(legacy), case["expected"]["old"]["rewrite"]);
        assert_eq!(json!(prepared), case["expected"]["bridge"]["rewrite"]);
        if legacy.is_some() && json!(legacy) != input {
            lost += 1;
            assert_eq!(json!(prepared), input);
        }
    }
    assert!(lost > 0);
}
