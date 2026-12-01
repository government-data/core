//! The quality dimensions measured per field and cut (decision 0095): the
//! `measures:` section of a table's global rules, apart from its rules.
//! Each dimension's formula is fixed by the platform; a measure names the
//! fields it reads and a few parameters. Nothing is checked here beyond
//! the shape; compiling a measure checks its fields and parameters.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::at::{At, Position};
use crate::model::{Fields, Text};

/// The six dimensions' measures, each optional.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Measures {
    /// The fields whose share of empty or null records is measured.
    pub completeness: Option<At<FieldList>>,
    /// Each field and the kind of value it must hold.
    #[serde(default)]
    pub validity: BTreeMap<String, At<Validity>>,
    /// Each field whose values must not repeat.
    #[serde(default)]
    pub uniqueness: BTreeMap<String, At<Uniqueness>>,
    /// Pairs of income and expenses.
    #[serde(default)]
    pub accuracy: Vec<At<Accuracy>>,
    /// Each field (set A, summed) and what its sum must equal (set B).
    #[serde(default)]
    pub consistency: BTreeMap<String, At<Consistency>>,
    pub timeliness: Option<At<Timeliness>>,
}

/// Where a measure counts: the records of a declared population and those
/// where a condition holds; all records when neither is given.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub population: Option<At<String>>,
    pub when: Option<At<String>>,
}

/// Fields as a list, or as a map of each field to its scope.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[serde(untagged)]
pub enum FieldList {
    Names(Vec<At<String>>),
    Scoped(BTreeMap<String, At<Scope>>),
}

impl FieldList {
    /// Each field, where it is written, and its scope.
    pub fn entries(&self) -> Vec<(&str, Position, Option<&Scope>)> {
        match self {
            Self::Names(names) => names
                .iter()
                .map(|n| (n.value.as_str(), n.at, None))
                .collect(),
            Self::Scoped(map) => map
                .iter()
                .map(|(n, s)| (n.as_str(), s.at, Some(&s.value)))
                .collect(),
        }
    }
}

/// The kinds of value validity checks, each with its fixed check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ValidityKind {
    /// No spaces.
    Document,
    /// Letters, spaces, `'`, `-` and `.` only.
    Name,
    /// Exactly ten digits.
    Phone,
    /// `text@text.text`.
    Email,
    /// Within a range of dates.
    Date,
    /// A number.
    Financial,
}

impl ValidityKind {
    /// Its name as the YAML writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Name => "name",
            Self::Phone => "phone",
            Self::Email => "email",
            Self::Date => "date",
            Self::Financial => "financial",
        }
    }
}

/// A field's validity: its kind (`document`), or a map with the kind, a
/// date's range and a scope (`{ date: { min: "1900-01-01", max: ":cut" } }`,
/// `{ kind: phone, population: individuals }`).
#[derive(Debug, Clone, PartialEq)]
pub struct Validity {
    pub kind: ValidityKind,
    /// `date`: the first and last valid dates, a date or `:cut`.
    pub min: Option<At<Text>>,
    pub max: Option<At<Text>>,
    pub scope: Scope,
}

/// Validity as the YAML writes it, for the JSON Schema only.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum ValidityShape {
    Kind(ValidityKind),
    Map {
        kind: Option<ValidityKind>,
        date: Option<DateRange>,
        population: Option<String>,
        when: Option<String>,
    },
}

impl JsonSchema for Validity {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Validity".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        ValidityShape::json_schema(generator)
    }
}

/// The valid dates of a `date`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DateRange {
    pub min: Option<At<Text>>,
    pub max: Option<At<Text>>,
}

/// A field whose values must not repeat: by default the field is the key.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Uniqueness {
    pub key: Option<At<Fields>>,
    /// Compare letters and digits only, in upper case.
    pub normalize: Option<At<bool>>,
    pub population: Option<At<String>>,
    pub when: Option<At<String>>,
}

/// Income and expenses, measured together.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Accuracy {
    pub income: At<String>,
    pub expenses: At<String>,
    pub population: Option<At<String>>,
    pub when: Option<At<String>>,
}

/// A field's sum (set A) against set B.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Consistency {
    pub b: At<SetB>,
    pub population: Option<At<String>>,
    pub when: Option<At<String>>,
}

/// Set B: an expression over the same records, summed, or a reference's
/// column summed whole (`{ reference: statements.Income }`).
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[serde(untagged)]
pub enum SetB {
    Expression(String),
    Reference { reference: String },
}

/// How recently the fields were updated, against the days each record's
/// risk profile allows.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Timeliness {
    pub fields: Vec<At<String>>,
    /// The general update date; by default the mapping's `updated` field.
    pub date: Option<At<String>>,
    /// A field's own update date, where it has one.
    #[serde(default)]
    pub dates: BTreeMap<String, At<String>>,
    /// The field holding each record's risk profile.
    pub profile: Option<At<String>>,
    /// The days each profile allows.
    #[serde(default)]
    pub days: BTreeMap<String, At<u32>>,
    /// The days allowed for a profile not listed, an empty one, or every
    /// record without `profile`; by default [`DEFAULT_DAYS`].
    pub default_days: Option<At<u32>>,
    pub population: Option<At<String>>,
    pub when: Option<At<String>>,
}

/// The days a record may go without update when nothing else says.
pub const DEFAULT_DAYS: u32 = 365;

const VALIDITY: &str =
    "a kind (document, name, phone, email, date, financial) or a map with kind, date, population, when";
const SET_B: &str = "an expression or { reference: dataset.column }";
const FIELDS: &str = "a list of fields or a map of fields to { population, when }";

impl<'de> Deserialize<'de> for Validity {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Validity;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(VALIDITY)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Validity, E> {
                Ok(Validity {
                    kind: kind(v)?,
                    min: None,
                    max: None,
                    scope: Scope::default(),
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Validity, A::Error> {
                let (mut kind_of, mut range) = (None::<String>, None::<DateRange>);
                let mut scope = Scope::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "kind" => kind_of = Some(map.next_value()?),
                        "date" => range = Some(map.next_value()?),
                        "population" => scope.population = Some(map.next_value()?),
                        "when" => scope.when = Some(map.next_value()?),
                        other => {
                            const KEYS: &[&str] = &["kind", "date", "population", "when"];
                            return Err(de::Error::unknown_field(other, KEYS));
                        }
                    }
                }
                let kind_of = match (kind_of, &range) {
                    (Some(_), Some(_)) => return Err(de::Error::custom(VALIDITY)),
                    (Some(k), None) => kind(&k)?,
                    (None, Some(_)) => ValidityKind::Date,
                    (None, None) => return Err(de::Error::missing_field("kind")),
                };
                let (min, max) = range.map_or((None, None), |r| (r.min, r.max));
                Ok(Validity {
                    kind: kind_of,
                    min,
                    max,
                    scope,
                })
            }
        }
        d.deserialize_any(V)
    }
}

fn kind<E: de::Error>(name: &str) -> Result<ValidityKind, E> {
    const KINDS: &[&str] = &["document", "name", "phone", "email", "date", "financial"];
    Ok(match name {
        "document" => ValidityKind::Document,
        "name" => ValidityKind::Name,
        "phone" => ValidityKind::Phone,
        "email" => ValidityKind::Email,
        "date" => ValidityKind::Date,
        "financial" => ValidityKind::Financial,
        other => return Err(E::unknown_variant(other, KINDS)),
    })
}

impl<'de> Deserialize<'de> for SetB {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = SetB;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(SET_B)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<SetB, E> {
                Ok(SetB::Expression(v.to_string()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SetB, A::Error> {
                let (key, value): (String, String) =
                    map.next_entry()?.ok_or_else(|| de::Error::custom(SET_B))?;
                if key != "reference" {
                    return Err(de::Error::unknown_field(&key, &["reference"]));
                }
                if map.next_key::<String>()?.is_some() {
                    return Err(de::Error::custom(SET_B));
                }
                Ok(SetB::Reference { reference: value })
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for FieldList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = FieldList;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(FIELDS)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<FieldList, A::Error> {
                let mut names = Vec::new();
                while let Some(name) = seq.next_element()? {
                    names.push(name);
                }
                Ok(FieldList::Names(names))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<FieldList, A::Error> {
                let mut out = BTreeMap::new();
                while let Some((k, v)) = map.next_entry::<String, At<Scope>>()? {
                    if out.insert(k.clone(), v).is_some() {
                        return Err(de::Error::custom(format!("duplicate field `{k}`")));
                    }
                }
                Ok(FieldList::Scoped(out))
            }
        }
        d.deserialize_any(V)
    }
}
