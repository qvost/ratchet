use crate::error::{Problem, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Scalar {
    Boolean(bool),
    Integer(i64),
    String(String),
}

pub type Record = BTreeMap<String, Scalar>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Boolean,
    Integer,
    String,
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    #[default]
    Always,
    Maybe,
    Never,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub optional: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept: Option<Vec<Scalar>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emit: Option<Vec<Scalar>>,
    #[serde(default)]
    pub write: Presence,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Scalar>,
}

impl Field {
    pub fn accepts(&self, value: &Scalar) -> bool {
        matches!(
            (self.kind, value),
            (Kind::Integer, Scalar::Integer(_))
                | (Kind::Boolean, Scalar::Boolean(_))
                | (Kind::String, Scalar::String(_))
        ) && self
            .accept
            .as_ref()
            .is_none_or(|values| values.contains(value))
    }

    pub fn domain(&self) -> &[Scalar] {
        if self.write == Presence::Never {
            return &[];
        }
        self.emit
            .as_deref()
            .or(self.accept.as_deref())
            .unwrap_or_default()
    }

    fn validate(&self, name: &str) -> Result<()> {
        if self.kind == Kind::Unsupported {
            return Err(Problem::unsupported(format!(
                "{name} must use boolean, integer or string"
            )));
        }
        if !self.optional && (self.write != Presence::Always || self.default.is_some()) {
            return Err(Problem::invalid(format!(
                "{name} must be optional to omit it or add a rewrite default"
            )));
        }
        if self.write == Presence::Never && self.emit.is_some() {
            return Err(Problem::invalid(format!(
                "{name} cannot emit with write=never"
            )));
        }
        if self.write != Presence::Never && self.domain().is_empty() {
            return Err(Problem::invalid(format!(
                "{name} needs a finite emit or accept list"
            )));
        }
        for values in [&self.accept, &self.emit].into_iter().flatten() {
            if values.len() > 1024 {
                return Err(Problem::unsupported(format!(
                    "{name} supports up to 1024 values per list"
                )));
            }
            if values.is_empty() || values.iter().collect::<BTreeSet<_>>().len() != values.len() {
                return Err(Problem::invalid(format!(
                    "{name} needs nonempty lists of unique values"
                )));
            }
            if values.iter().any(|value| !self.accepts(value)) {
                return Err(Problem::invalid(format!(
                    "{name} includes a value outside its reader domain"
                )));
            }
        }
        if self.default.as_ref().is_some_and(|v| !self.accepts(v)) {
            return Err(Problem::invalid(format!(
                "{name} has an invalid rewrite default"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Unknown {
    Reject,
    Drop,
    Preserve,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    pub label: String,
    pub unknown: Unknown,
    pub fields: BTreeMap<String, Field>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Version {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
    Rewrite,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Process {
    pub name: String,
    pub access: Vec<Access>,
    #[serde(default)]
    pub after: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: i64,
    pub stream: String,
    pub old: Schema,
    pub new: Schema,
    pub processes: Vec<Process>,
    pub retained: Vec<Record>,
}

fn identifier(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 80
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(Problem::invalid(format!(
            "invalid name {s:?}, use 1 to 80 ASCII letters, digits, dots, underscores or hyphens"
        )));
    }
    Ok(())
}

impl Manifest {
    /// Keep the old application's reader constraints and writer domain. Pass
    /// unknown keys through unchanged when reserializing a retained record.
    pub fn bridge(&self) -> Schema {
        let mut codec = self.old.clone();
        codec.label = ["bridge", "bridge.1", "bridge.2"]
            .into_iter()
            .find(|label| *label != self.old.label && *label != self.new.label)
            .unwrap()
            .into();
        codec.unknown = Unknown::Preserve;
        codec
    }

    pub fn waves(&self) -> (Self, Self) {
        let bridge = self.bridge();
        let prepare = Self {
            new: bridge.clone(),
            ..self.clone()
        };
        let rollout = Self {
            old: bridge,
            ..self.clone()
        };
        (prepare, rollout)
    }

    pub fn schema(&self, version: Version) -> &Schema {
        match version {
            Version::Old => &self.old,
            Version::New => &self.new,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.format != 1 {
            return Err(Problem::unsupported(format!(
                "manifest format {} is unsupported, expected 1",
                self.format
            )));
        }
        identifier(&self.stream)?;
        if self.old.label == self.new.label {
            return Err(Problem::invalid("old and new labels must differ"));
        }
        for schema in [&self.old, &self.new] {
            identifier(&schema.label)?;
            if schema.fields.len() > 64 {
                return Err(Problem::unsupported(
                    "format 1 supports up to 64 fields per schema",
                ));
            }
            for (key, field) in &schema.fields {
                identifier(key)?;
                field.validate(&format!("{}.{}", schema.label, key))?;
            }
        }
        if self.retained.iter().any(|record| record.len() > 128) {
            return Err(Problem::unsupported(
                "retained records support up to 128 fields",
            ));
        }
        if self.processes.is_empty() {
            return Err(Problem::invalid("at least one process is required"));
        }
        if self.processes.len() > 16 {
            return Err(Problem::unsupported("format 1 supports up to 16 processes"));
        }
        let mut names = BTreeSet::new();
        for p in &self.processes {
            identifier(&p.name)?;
            if !names.insert(&p.name) {
                return Err(Problem::invalid(format!("duplicate process {}", p.name)));
            }
            if p.access.is_empty()
                || p.access.iter().collect::<BTreeSet<_>>().len() != p.access.len()
            {
                return Err(Problem::invalid(format!(
                    "{} needs a nonempty list of unique access modes",
                    p.name
                )));
            }
        }
        let mut installed = BTreeSet::new();
        for p in &self.processes {
            if let Some(missing) = p.after.iter().find(|name| !names.contains(name)) {
                return Err(Problem::invalid(format!(
                    "{} depends on missing process {missing}",
                    p.name
                )));
            }
        }
        while installed.len() < names.len() {
            let previous = installed.len();
            for p in &self.processes {
                if p.after.iter().all(|name| installed.contains(name)) {
                    installed.insert(&p.name);
                }
            }
            if previous == installed.len() {
                return Err(Problem::invalid("process dependencies contain a cycle"));
            }
        }
        Ok(())
    }
}
