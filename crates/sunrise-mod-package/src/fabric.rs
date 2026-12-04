//! Fabric JAR metadata inspection used by Java-mod preflight and dependency planning.
//!
//! Reading metadata is not Java execution. This module never loads classes or invokes mod code.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, io::Read, path::Path};

pub const METADATA: &str = "fabric.mod.json";
const MAX_METADATA: u64 = 1 << 20;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Metadata {
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    pub id: String,
    pub version: String,
    pub name: Option<String>,
    pub environment: Option<String>,
    #[serde(default)]
    pub entrypoints: BTreeMap<String, Vec<EntryPoint>>,
    #[serde(default)]
    pub depends: BTreeMap<String, Value>,
    #[serde(default)]
    pub recommends: BTreeMap<String, Value>,
    #[serde(default)]
    pub suggests: BTreeMap<String, Value>,
    #[serde(default)]
    pub conflicts: BTreeMap<String, Value>,
    #[serde(default)]
    pub breaks: BTreeMap<String, Value>,
    #[serde(default)]
    pub jars: Vec<NestedJar>,
    #[serde(default)]
    pub mixins: Vec<Value>,
    #[serde(rename = "accessWidener")]
    pub access_widener: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum EntryPoint {
    Class(String),
    Adapter { value: String, adapter: Option<String> },
}

impl EntryPoint {
    pub fn class_name(&self) -> &str {
        match self {
            Self::Class(value) | Self::Adapter { value, .. } => value,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NestedJar {
    pub file: String,
}

impl Metadata {
    pub fn parse(text: &str) -> Result<Self, String> {
        let metadata: Self =
            serde_json::from_str(text).map_err(|e| format!("{METADATA}: {e}"))?;
        if metadata.schema_version != 1 {
            return Err(format!(
                "{METADATA}: schemaVersion {}; only version 1 is supported",
                metadata.schema_version
            ));
        }
        let id_ok = (1..=64).contains(&metadata.id.len())
            && metadata.id.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
            })
            && metadata.id.as_bytes()[0].is_ascii_lowercase();
        if !id_ok || metadata.version.trim().is_empty() {
            return Err(format!("{METADATA}: invalid mod id or empty version"));
        }
        if let Some(environment) = &metadata.environment
            && !matches!(environment.as_str(), "*" | "client" | "server")
        {
            return Err(format!("{METADATA}: invalid environment {environment:?}"));
        }
        for (name, requirement) in metadata.depends.iter()
            .chain(metadata.recommends.iter())
            .chain(metadata.suggests.iter())
            .chain(metadata.conflicts.iter())
            .chain(metadata.breaks.iter())
        {
            if name.trim().is_empty() || !valid_requirement(requirement) {
                return Err(format!("{METADATA}: invalid dependency declaration for {name:?}"));
            }
        }
        for entries in metadata.entrypoints.values() {
            if entries.iter().any(|entry| entry.class_name().trim().is_empty()) {
                return Err(format!("{METADATA}: entrypoint class name is empty"));
            }
        }
        for nested in &metadata.jars {
            validate_jar_path(&nested.file)?;
        }
        if let Some(path) = &metadata.access_widener {
            validate_jar_path(path)?;
        }
        Ok(metadata)
    }

    /// Reads the raw metadata entry from a JAR. No class is loaded or executed.
    pub fn read_json_from_jar(path: &Path) -> Result<String, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        let mut found = None;
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).map_err(|e| e.to_string())?;
            if entry.name().map_err(|e| e.to_string())? == METADATA
                && found.replace(index).is_some()
            {
                return Err(format!("{METADATA}: appears more than once"));
            }
        }
        let index = found.ok_or_else(|| format!("{METADATA}: missing from JAR"))?;
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        if entry.size() > MAX_METADATA {
            return Err(format!("{METADATA}: exceeds the metadata size limit"));
        }
        let mut text = String::new();
        entry.take(MAX_METADATA + 1)
            .read_to_string(&mut text)
            .map_err(|e| format!("{METADATA}: {e}"))?;
        Ok(text)
    }

    /// Parses JAR metadata without loading or executing any class.
    pub fn from_jar(path: &Path) -> Result<Self, String> {
        Self::parse(&Self::read_json_from_jar(path)?)
    }

    pub fn required_dependencies(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.depends.iter().map(|(id, requirement)| (id.as_str(), requirement))
    }
}

fn valid_requirement(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(values) => {
            !values.is_empty()
                && values.iter().all(|value| value.as_str().is_some_and(|s| !s.trim().is_empty()))
        }
        _ => false,
    }
}

fn validate_jar_path(path: &str) -> Result<(), String> {
    let invalid = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.bytes().any(|b| b.is_ascii_control())
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..");
    if invalid {
        return Err(format!("{METADATA}: unsafe JAR path {path:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const METADATA_JSON: &str = r#"{
      "schemaVersion": 1,
      "id": "example_mod",
      "version": "1.2.3",
      "name": "Example Mod",
      "environment": "*",
      "entrypoints": {
        "main": ["example.Main"],
        "client": [{"value": "example.Client", "adapter": "default"}]
      },
      "depends": {"minecraft": ">=1.21", "fabricloader": ">=0.16.0"},
      "recommends": {"modmenu": "*"},
      "jars": [{"file": "META-INF/jars/library.jar"}],
      "mixins": ["example.mixins.json"],
      "accessWidener": "example.accesswidener"
    }"#;

    #[test]
    fn parses_fabric_metadata_and_entrypoints() {
        let metadata = Metadata::parse(METADATA_JSON).unwrap();
        assert_eq!(metadata.id, "example_mod");
        assert_eq!(metadata.entrypoints["main"][0].class_name(), "example.Main");
        assert_eq!(metadata.entrypoints["client"][0].class_name(), "example.Client");
        assert_eq!(
            metadata.required_dependencies().count(),
            2
        );
        assert_eq!(metadata.jars[0].file, "META-INF/jars/library.jar");
    }

    #[test]
    fn rejects_invalid_ids_and_nested_jar_traversal() {
        let invalid_id = METADATA_JSON.replace("example_mod", "../bad");
        assert!(Metadata::parse(&invalid_id).is_err());
        let invalid_jar = METADATA_JSON.replace(
            "META-INF/jars/library.jar",
            "META-INF/jars/../../outside.jar",
        );
        assert!(Metadata::parse(&invalid_jar).is_err());
    }

    #[test]
    fn reads_metadata_without_loading_jar_classes() {
        let dir = std::env::temp_dir().join(format!("fabric-metadata-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("example.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file(METADATA, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(METADATA_JSON.as_bytes()).unwrap();
        zip.start_file("example/Main.class", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"not executed").unwrap();
        zip.finish().unwrap();
        assert_eq!(Metadata::from_jar(&path).unwrap().id, "example_mod");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
