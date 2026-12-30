//! Compile all data operations into transitions between concrete records.
//! Every record can be acted on independently, so multiplicity is irrelevant.
use crate::codec::Fault;
use crate::error::{Problem, Result};
use crate::model::{Access, Manifest, Presence, Record, Schema, Version};
use std::collections::BTreeMap;
use std::rc::Rc;

pub type Id = usize;

pub struct Corpus {
    pub records: Vec<Rc<Record>>,
    pub retained: Vec<Id>,
    pub writes: [Vec<Id>; 2],
    pub rewrites: [Vec<std::result::Result<Id, Fault>>; 2],
}

struct Builder {
    index: BTreeMap<Rc<Record>, Id>,
    records: Vec<Rc<Record>>,
    bytes: usize,
    limit: usize,
}

impl Builder {
    fn insert(&mut self, record: Record) -> Result<Id> {
        if let Some(id) = self.index.get(&record) {
            return Ok(*id);
        }
        let id = self.records.len();
        if id >= self.limit {
            return Err(Problem::inconclusive(format!(
                "more than {} distinct records, adjust --max-records or narrow the writer domains",
                self.limit
            )));
        }
        self.bytes += serde_json::to_vec(&record).unwrap().len() + 128 * record.len();
        if self.bytes > 16 * 1024 * 1024 {
            return Err(Problem::inconclusive(
                "compiled records exceed the 16 MiB data budget",
            ));
        }
        let record = Rc::new(record);
        self.index.insert(Rc::clone(&record), id);
        self.records.push(record);
        Ok(id)
    }

    fn writes(&mut self, schema: &Schema) -> Result<Vec<Id>> {
        let mut count = 1;
        for field in schema.fields.values() {
            let choices = field.domain().len() + usize::from(field.write != Presence::Always);
            if count > self.limit / choices {
                return Err(Problem::inconclusive(format!(
                    "{} produces more than {} records, adjust --max-records or narrow the writer domains",
                    schema.label, self.limit
                )));
            }
            count *= choices;
        }
        // Mixed radix enumeration avoids materializing a Cartesian product.
        (0..count)
            .map(|mut rank| {
                let mut row = Record::new();
                for (key, field) in &schema.fields {
                    let domain = field.domain();
                    let choices = domain.len() + usize::from(field.write != Presence::Always);
                    if let Some(value) = domain.get(rank % choices) {
                        row.insert(key.clone(), value.clone());
                    }
                    rank /= choices;
                }
                self.insert(row)
            })
            .collect()
    }
}

impl Corpus {
    pub fn compile(spec: &Manifest, limit: usize) -> Result<Self> {
        let mut builder = Builder {
            index: BTreeMap::new(),
            records: vec![],
            bytes: 0,
            limit,
        };
        let retained = spec
            .retained
            .iter()
            .map(|r| builder.insert(r.clone()))
            .collect::<Result<_>>()?;
        let mut writes = [vec![], vec![]];
        let mut rewrites = [vec![], vec![]];
        if spec
            .processes
            .iter()
            .any(|p| p.access.contains(&Access::Write))
        {
            for codec in [Version::Old, Version::New] {
                writes[codec as usize] = builder.writes(spec.schema(codec))?;
            }
        }
        // Close under either serializer. Reachability in a specific deployment
        // is checked separately, never inferred from membership in this set.
        let mut id = 0;
        while id < builder.records.len() {
            for codec in [Version::Old, Version::New] {
                let output = spec.schema(codec).rewrite(&builder.records[id]);
                let transition = match output {
                    Ok(row) => Ok(builder.insert(row)?),
                    Err(fault) => Err(fault),
                };
                rewrites[codec as usize].push(transition);
            }
            id += 1;
        }
        Ok(Self {
            records: builder.records,
            retained,
            writes,
            rewrites,
        })
    }
}
