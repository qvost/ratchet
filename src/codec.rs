use crate::model::{Presence, Record, Schema, Unknown};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fault {
    Decode { field: String, reason: String },
    FieldLoss { fields: Vec<String>, output: Record },
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode { field, reason } => write!(f, "cannot decode {field:?} ({reason})"),
            Self::FieldLoss { fields, .. } => write!(f, "rewrite discards {}", fields.join(", ")),
        }
    }
}

impl Schema {
    pub fn can_emit(&self, input: &Record) -> bool {
        input.keys().all(|key| self.fields.contains_key(key))
            && self.fields.iter().all(|(key, field)| match input.get(key) {
                Some(value) => field.domain().contains(value),
                None => field.write != Presence::Always,
            })
    }

    pub fn read(&self, input: &Record) -> Result<(), Fault> {
        for (name, field) in &self.fields {
            let reason = match input.get(name) {
                None if !field.optional => "missing required field",
                Some(value) if !field.accepts(value) => "wrong type or disallowed value",
                _ => continue,
            };
            return Err(Fault::Decode {
                field: name.clone(),
                reason: reason.into(),
            });
        }
        if self.unknown == Unknown::Reject
            && let Some(key) = input.keys().find(|key| !self.fields.contains_key(*key))
        {
            return Err(Fault::Decode {
                field: key.clone(),
                reason: "unknown field".into(),
            });
        }
        Ok(())
    }

    /// Decode, then serialize a record without applying a business edit.
    /// Capture the lossy output too, so a counterexample can be replayed.
    pub fn rewrite(&self, input: &Record) -> Result<Record, Fault> {
        self.read(input)?;
        let mut output = input.clone();
        if self.unknown == Unknown::Drop {
            output.retain(|name, _| self.fields.contains_key(name));
        }
        for (key, field) in &self.fields {
            if let Some(value) = &field.default {
                output.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        let fields: Vec<_> = input
            .keys()
            .filter(|key| !output.contains_key(*key))
            .cloned()
            .collect();
        if fields.is_empty() {
            Ok(output)
        } else {
            Err(Fault::FieldLoss { fields, output })
        }
    }
}
