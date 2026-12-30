use crate::error::{Problem, Result};
use serde::de::{self, DeserializeOwned, MapAccess, SeqAccess};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

// Reject duplicate keys before serde_json can silently replace a field. The
// manifest format excludes null and floats. Reports may use null for absence.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Strict;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object, array, string, signed integer or boolean")
            }
            fn visit_bool<E>(self, b: bool) -> std::result::Result<Strict, E> {
                Ok(Strict(b.into()))
            }
            fn visit_unit<E>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_i64<E>(self, n: i64) -> std::result::Result<Strict, E> {
                Ok(Strict(n.into()))
            }
            fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Strict, E> {
                i64::try_from(n)
                    .map(|v| Strict(v.into()))
                    .map_err(E::custom)
            }
            fn visit_str<E>(self, s: &str) -> std::result::Result<Strict, E> {
                Ok(Strict(s.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut items = Vec::new();
                while let Some(Strict(v)) = seq.next_element()? {
                    items.push(v);
                }
                Ok(Strict(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut object = serde_json::Map::new();
                while let Some((k, Strict(v))) = map.next_entry::<String, Strict>()? {
                    if object.contains_key(&k) {
                        return Err(de::Error::custom(format!("duplicate key {k:?}")));
                    }
                    object.insert(k, v);
                }
                Ok(Strict(Value::Object(object)))
            }
        }
        d.deserialize_any(Visitor)
    }
}

fn contains_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.iter().any(contains_null),
        Value::Object(map) => map.values().any(contains_null),
        _ => false,
    }
}

fn read(path: &Path, limit_mib: usize) -> Result<Value> {
    let input: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        Box::new(
            File::open(path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?,
        )
    };
    let mut bytes = vec![];
    let limit = limit_mib * 1024 * 1024;
    input.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Problem::unsupported(format!(
            "input exceeds {limit_mib} MiB"
        )));
    }
    let Strict(value) = serde_json::from_slice(&bytes)
        .map_err(|e| Problem::invalid(format!("{}: {e}", path.display())))?;
    Ok(value)
}

pub fn load<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let value = read(path, 1)?;
    if contains_null(&value) {
        return Err(Problem::invalid("null is outside manifest format 1"));
    }
    serde_path_to_error::deserialize(value)
        .map_err(|e| Problem::invalid(format!("{}: {e}", path.display())))
}

pub fn report(path: &Path) -> Result<Value> {
    read(path, 16)
}
