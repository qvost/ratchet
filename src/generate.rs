use crate::codec::Fault;
use crate::corpus::Corpus;
use crate::error::{Problem, Result};
use crate::model::{Kind, Manifest, Record, Scalar, Schema};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

fn expected(schema: &Schema, row: &Record) -> Value {
    let rewrite = match schema.rewrite(row) {
        Ok(record) | Err(Fault::FieldLoss { output: record, .. }) => Some(record),
        Err(Fault::Decode { .. }) => None,
    };
    json!({"read": rewrite.is_some(), "rewrite":rewrite,"write":schema.can_emit(row).then_some(row)})
}

fn controls(schema: &Schema, cases: &mut BTreeSet<Record>) -> Result<()> {
    let sample: Record = schema
        .fields
        .iter()
        .filter_map(|(k, f)| f.domain().first().map(|v| (k.clone(), v.clone())))
        .collect();
    if serde_json::to_vec(&sample).unwrap().len() * (2 + schema.fields.len() * 2) > 16 * 1024 * 1024
    {
        return Err(Problem::inconclusive(
            "negative controls exceed 16 MiB, use shorter sample values",
        ));
    }
    cases.insert(sample.clone());
    let mut extra = sample.clone();
    // Manifest field names cannot contain a space.
    extra.insert("extra key".into(), Scalar::Boolean(true));
    cases.insert(extra);
    for (key, field) in &schema.fields {
        let mut row = sample.clone();
        row.remove(key);
        cases.insert(row);
        let mut row = sample.clone();
        row.insert(
            key.clone(),
            if field.kind == Kind::Boolean {
                Scalar::Integer(1)
            } else {
                Scalar::Boolean(true)
            },
        );
        cases.insert(row);
    }
    Ok(())
}

fn write(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    let mut file = File::create_new(dir.join(name))?;
    file.write_all(data)?;
    Ok(())
}

pub fn generate(spec: &Manifest, out: &Path, max_records: usize) -> Result<usize> {
    let corpus = Corpus::compile(spec, max_records)?;
    let (prepare, rollout) = spec.waves();
    let bridge = &prepare.new;
    let schemas = json!({"old":spec.old,"bridge":bridge,"new":spec.new});
    // A quoted JSON string keeps schema values out of executable Python syntax.
    let adapter = include_str!("../templates/adapter.py").replace(
        "__RATCHET_SCHEMAS__",
        &json!(schemas.to_string()).to_string(),
    );
    let mut extra = BTreeSet::new();
    controls(&spec.old, &mut extra)?;
    controls(&spec.new, &mut extra)?;
    let bridge_corpus = Corpus::compile(&rollout, max_records)?;
    let inputs: BTreeSet<_> = corpus
        .records
        .iter()
        .chain(&bridge_corpus.records)
        .map(|row| row.as_ref())
        .chain(&extra)
        .collect();
    let mut fixtures = vec![];
    for &input in &inputs {
        let case = json!({"input":input,"expected":{
            "old":expected(&spec.old,input),"bridge":expected(bridge,input),"new":expected(&spec.new,input)
        }});
        serde_json::to_writer(&mut fixtures, &case).unwrap();
        fixtures.push(b'\n');
        if fixtures.len() > 32 * 1024 * 1024 {
            return Err(Problem::inconclusive(
                "generated cases exceed 32 MiB, narrow the writer domains",
            ));
        }
    }
    let prepare = serde_json::to_vec_pretty(&prepare).unwrap();
    let rollout = serde_json::to_vec_pretty(&rollout).unwrap();
    if prepare.len().max(rollout.len()) > 1_048_576 {
        return Err(Problem::inconclusive("generated manifests exceed 1 MiB"));
    }
    fs::create_dir(out).map_err(|error| {
        Problem::invalid(format!(
            "cannot create {}: {error}. Choose a new directory under an existing parent",
            out.display()
        ))
    })?;
    write(out, "prepare.json", &prepare)?;
    write(out, "rollout.json", &rollout)?;
    write(out, "adapter.py", adapter.as_bytes())?;
    write(
        out,
        "test_codecs.py",
        include_bytes!("../templates/test_codecs.py"),
    )?;
    write(out, "fixtures.jsonl", &fixtures)?;
    Ok(inputs.len())
}
