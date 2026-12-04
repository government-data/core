//! The sources a configuration release declares (quality-sdk decision
//! 0025, point 4): `catalog/sources/<source>.yaml`, a driver and the
//! fields that are not secret. Never a secret: a source's user and
//! password are written by an administrator on the installation, who
//! finds the declaration prefilled. A declaration never changes a source
//! that exists. Pure: the store keeps them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::source::{Source, SourceError};

/// A source's file of the release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SourceIn {
    pub name: String,
    pub yaml: String,
}

/// A source as the release declares it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Declared {
    pub name: String,
    pub driver: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    driver: String,
    #[serde(default)]
    fields: BTreeMap<String, Scalar>,
}

/// A field's value as YAML writes it: `1433` and `true` as well as text.
#[derive(Deserialize)]
#[serde(untagged)]
enum Scalar {
    Flag(bool),
    Number(u64),
    Text(String),
}

impl Scalar {
    fn text(self) -> String {
        match self {
            Scalar::Flag(b) => b.to_string(),
            Scalar::Number(n) => n.to_string(),
            Scalar::Text(t) => t,
        }
    }
}

/// The declaration in `s`, or why it is refused: `catalog/sources/<name>.yaml:
/// <reason>`, by field key only. Fields may be left out (the administrator
/// writes them); a secret one, an unknown one or a bad value refuses it.
pub fn declare(s: &SourceIn) -> Result<Declared, String> {
    let at = |why: String| format!("catalog/sources/{}.yaml: {why}", s.name);
    let file: File = serde_saphyr::from_str(&s.yaml)
        .map_err(|_| at("not a source's declaration (driver, fields)".into()))?;
    let source = Source {
        name: s.name.clone(),
        driver: file.driver,
        fields: file
            .fields
            .into_iter()
            .map(|(k, v)| (k, v.text()))
            .collect(),
        secrets: BTreeMap::new(),
    };
    if let Err(errors) = source.validate() {
        let wrong: Vec<String> = errors
            .iter()
            .filter_map(|e| match e {
                SourceError::Missing(_) => None,
                SourceError::Name => Some("not a source's name".into()),
                SourceError::UnknownDriver => Some(format!("driver {:?}: unknown", source.driver)),
                SourceError::UnknownField(k) => Some(format!("{k}: not a field of its driver")),
                SourceError::WrongPlace(k) => {
                    Some(format!("{k}: a secret, never written in a release"))
                }
                SourceError::Port(k) | SourceError::Value(k) => Some(format!("{k}: not a value")),
            })
            .collect();
        if !wrong.is_empty() {
            return Err(at(wrong.join("; ")));
        }
    }
    Ok(Declared {
        name: source.name,
        driver: source.driver,
        fields: source.fields,
    })
}
