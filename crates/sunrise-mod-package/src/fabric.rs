//! Fabric JAR metadata inspection used by Java-mod preflight and dependency planning.
//!
//! Reading metadata is not Java execution. This module never loads classes or invokes mod code.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::{BTreeMap, HashMap, HashSet}, io::Read, path::{Path, PathBuf}};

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
        if text.len() as u64 > MAX_METADATA {
            return Err(format!("{METADATA}: exceeds the metadata size limit"));
        }
        Ok(text)
    }

    /// Parses JAR metadata without loading or executing any class.
    pub fn from_jar(path: &Path) -> Result<Self, String> {
        Self::parse(&Self::read_json_from_jar(path)?)
    }

    /// Extracts Fabric's declared nested library JARs into a dedicated directory.
    ///
    /// The caller must provide a fresh destination directory. Each path is validated from
    /// metadata, archive entries are size-bounded, and no existing destination file is replaced.
    pub fn extract_nested_jars(&self, jar_path: &Path, destination: &Path) -> Result<Vec<PathBuf>, String> {
        const MAX_NESTED_COUNT: usize = 128;
        const MAX_NESTED_FILE: u64 = 64 << 20;
        const MAX_NESTED_TOTAL: u64 = 256 << 20;

        if self.jars.len() > MAX_NESTED_COUNT {
            return Err(format!("{METADATA}: too many nested JAR declarations"));
        }
        if destination.exists() {
            return Err(format!("{} already exists; nested JAR extraction requires a fresh directory", destination.display()));
        }
        std::fs::create_dir_all(destination)
            .map_err(|e| format!("{}: {e}", destination.display()))?;
        let result = (|| {
            let file = std::fs::File::open(jar_path)
                .map_err(|e| format!("{}: {e}", jar_path.display()))?;
            let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
            let mut total = 0u64;
            let mut extracted = Vec::with_capacity(self.jars.len());
            let mut seen = HashSet::new();
            for nested in &self.jars {
                validate_jar_path(&nested.file)?;
                if !seen.insert(nested.file.as_str()) {
                    return Err(format!("{METADATA}: duplicate nested JAR path {:?}", nested.file));
                }
                let mut entry = archive.by_name(&nested.file)
                    .map_err(|_| format!("{METADATA}: nested JAR {} is missing", nested.file))?;
                if entry.size() > MAX_NESTED_FILE {
                    return Err(format!("{METADATA}: nested JAR {} exceeds the size limit", nested.file));
                }
                total = total.checked_add(entry.size())
                    .ok_or_else(|| format!("{METADATA}: nested JAR size overflow"))?;
                if total > MAX_NESTED_TOTAL {
                    return Err(format!("{METADATA}: nested JARs exceed the total size limit"));
                }
                let relative = Path::new(&nested.file);
                let output = destination.join(relative);
                let parent = output.parent().ok_or_else(|| format!("invalid nested JAR path {}", nested.file))?;
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                let mut target = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&output)
                    .map_err(|e| format!("{}: {e}", output.display()))?;
                std::io::copy(&mut entry, &mut target)
                    .map_err(|e| format!("{}: {e}", output.display()))?;
                extracted.push(output);
            }
            Ok(extracted)
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(destination);
        }
        result
    }

    pub fn required_dependencies(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.depends.iter().map(|(id, requirement)| (id.as_str(), requirement))
    }
}

/// A required Fabric dependency that is not present in the inspected mod set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingDependency {
    pub owner: String,
    pub dependency: String,
    pub requirement: String,
}

/// A declared conflict or break against another installed mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub owner: String,
    pub dependency: String,
    pub relation: &'static str,
}

/// Dependency preflight result. Platform requirements are checked when their versions are supplied;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolution {
    /// Mod IDs in dependency-first order (cycles are reported separately).
    pub order: Vec<String>,
    pub missing_required: Vec<MissingDependency>,
    pub missing_optional: Vec<MissingDependency>,
    pub conflicts: Vec<Conflict>,
    pub cycles: Vec<Vec<String>>,
    pub duplicate_ids: Vec<String>,
    pub incompatible_required: Vec<VersionMismatch>,
    pub incompatible_optional: Vec<VersionMismatch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionMismatch {
    pub owner: String,
    pub dependency: String,
    pub requirement: String,
    pub installed: String,
    pub platform: bool,
}

const PLATFORM_DEPENDENCIES: [&str; 6] = ["minecraft", "java", "fabricloader", "fabric-api", "fabric-api-base", "fabric-lifecycle-events-v1"];

/// Resolves the required-mod graph from already-inspected metadata, without loading bytecode.
pub fn resolve_required(mods: &[Metadata]) -> Resolution {
    resolve_with_platform(mods, &BTreeMap::new())
}

/// Resolves dependencies and evaluates Fabric version requirements against installed mod versions
/// and any supplied platform versions (keys: minecraft, java, fabricloader, fabric-api, fabric-api-base, fabric-lifecycle-events-v1).
pub fn resolve_with_platform(
    mods: &[Metadata],
    platform_versions: &BTreeMap<String, String>,
) -> Resolution {
    let mut result = Resolution::default();
    let mut by_id = HashMap::new();
    for (index, metadata) in mods.iter().enumerate() {
        if by_id.insert(metadata.id.as_str(), index).is_some() {
            result.duplicate_ids.push(metadata.id.clone());
        }
    }
    let installed: HashSet<&str> = by_id.keys().copied().collect();
    for metadata in mods {
        for (dependency, requirement) in &metadata.depends {
            if let Some(version) = platform_versions.get(dependency) {
                if !requirement_matches(version, requirement) {
                    result.incompatible_required.push(VersionMismatch {
                        owner: metadata.id.clone(), dependency: dependency.clone(),
                        requirement: requirement.to_string(), installed: version.clone(), platform: true,
                    });
                }
            } else if PLATFORM_DEPENDENCIES.contains(&dependency.as_str()) {
                continue;
            } else if let Some(&index) = by_id.get(dependency.as_str()) {
                let version = &mods[index].version;
                if !requirement_matches(version, requirement) {
                    result.incompatible_required.push(VersionMismatch {
                        owner: metadata.id.clone(), dependency: dependency.clone(),
                        requirement: requirement.to_string(), installed: version.clone(), platform: false,
                    });
                }
            } else {
                result.missing_required.push(MissingDependency {
                    owner: metadata.id.clone(),
                    dependency: dependency.clone(),
                    requirement: requirement.to_string(),
                });
            }
        }
        for (dependency, requirement) in metadata.recommends.iter().chain(metadata.suggests.iter()) {
            let installed_version = platform_versions.get(dependency).cloned().or_else(|| {
                by_id.get(dependency.as_str()).map(|&index| mods[index].version.clone())
            });
            if let Some(version) = installed_version {
                if !requirement_matches(&version, requirement) {
                    result.incompatible_optional.push(VersionMismatch {
                        owner: metadata.id.clone(), dependency: dependency.clone(),
                        requirement: requirement.to_string(), installed: version,
                        platform: PLATFORM_DEPENDENCIES.contains(&dependency.as_str()),
                    });
                }
            } else if !PLATFORM_DEPENDENCIES.contains(&dependency.as_str()) {
                result.missing_optional.push(MissingDependency {
                    owner: metadata.id.clone(),
                    dependency: dependency.clone(),
                    requirement: requirement.to_string(),
                });
            }
        }
        for (relation, declarations) in [
            ("conflicts", &metadata.conflicts),
            ("breaks", &metadata.breaks),
        ] {
            for dependency in declarations.keys() {
                if installed.contains(dependency.as_str()) {
                    result.conflicts.push(Conflict {
                        owner: metadata.id.clone(),
                        dependency: dependency.clone(),
                        relation,
                    });
                }
            }
        }
    }

    fn visit(
        index: usize,
        mods: &[Metadata],
        by_id: &HashMap<&str, usize>,
        state: &mut [u8],
        stack: &mut Vec<usize>,
        order: &mut Vec<String>,
        cycles: &mut Vec<Vec<String>>,
    ) {
        if state[index] == 2 {
            return;
        }
        if state[index] == 1 {
            if let Some(start) = stack.iter().position(|&at| at == index) {
                let mut cycle: Vec<String> = stack[start..]
                    .iter()
                    .map(|&at| mods[at].id.clone())
                    .collect();
                cycle.push(mods[index].id.clone());
                if !cycles.contains(&cycle) {
                    cycles.push(cycle);
                }
            }
            return;
        }
        state[index] = 1;
        stack.push(index);
        for dependency in mods[index].depends.keys() {
            if PLATFORM_DEPENDENCIES.contains(&dependency.as_str()) {
                continue;
            }
            if let Some(&needed) = by_id.get(dependency.as_str()) {
                visit(needed, mods, by_id, state, stack, order, cycles);
            }
        }
        stack.pop();
        state[index] = 2;
        order.push(mods[index].id.clone());
    }

    let mut state = vec![0; mods.len()];
    let mut stack = Vec::new();
    for index in 0..mods.len() {
        visit(index, mods, &by_id, &mut state, &mut stack, &mut result.order, &mut result.cycles);
    }
    result.missing_required.sort_by(|a, b| (&a.owner, &a.dependency).cmp(&(&b.owner, &b.dependency)));
    result.missing_optional.sort_by(|a, b| (&a.owner, &a.dependency).cmp(&(&b.owner, &b.dependency)));
    result.conflicts.sort_by(|a, b| (&a.owner, &a.dependency, a.relation).cmp(&(&b.owner, &b.dependency, b.relation)));
    result.incompatible_required.sort_by(|a, b| (&a.owner, &a.dependency).cmp(&(&b.owner, &b.dependency)));
    result.incompatible_optional.sort_by(|a, b| (&a.owner, &a.dependency).cmp(&(&b.owner, &b.dependency)));
    result.duplicate_ids.sort();
    result.duplicate_ids.dedup();
    result
}

/// Checks one Fabric dependency declaration. Arrays are alternatives; a string is a
/// semver requirement, with exact-string fallback for non-semver mod versions.
pub fn requirement_matches(installed: &str, requirement: &Value) -> bool {
    match requirement {
        Value::Array(alternatives) => alternatives.iter().any(|candidate| requirement_matches(installed, candidate)),
        Value::String(spec) if spec.trim() == "*" => true,
        Value::String(spec) => {
            let Some(version) = parse_version(installed) else { return installed == spec; };
            if let Ok(requirement) = semver::VersionReq::parse(spec) {
                requirement.matches(&version)
            } else {
                installed == spec
            }
        }
        _ => false,
    }
}

fn parse_version(input: &str) -> Option<semver::Version> {
    let input = input.trim().strip_prefix('v').unwrap_or(input.trim());
    if let Ok(version) = semver::Version::parse(input) {
        return Some(version);
    }
    let split = input.find('-').or_else(|| input.find('+')).unwrap_or(input.len());
    let core = &input[..split];
    let suffix = &input[split..];
    let pieces: Vec<&str> = core.split('.').collect();
    if pieces.is_empty() || pieces.len() > 3 || pieces.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut normalized = pieces.join(".");
    while normalized.split('.').count() < 3 {
        normalized.push_str(".0");
    }
    normalized.push_str(suffix);
    semver::Version::parse(&normalized).ok()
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
    fn resolves_dependency_order_and_reports_missing_conflicts_and_cycles() {
        let base = Metadata::parse(METADATA_JSON).unwrap();
        let mut dependent = base.clone();
        dependent.id = "dependent".into();
        dependent.depends = BTreeMap::from([
            ("example_mod".into(), Value::String(">=1.0".into())),
            ("missing_lib".into(), Value::String("*".into())),
            ("minecraft".into(), Value::String("26.3".into())),
        ]);
        dependent.conflicts = BTreeMap::from([
            ("example_mod".into(), Value::String("*".into())),
        ]);
        let resolution = resolve_required(&[dependent, base]);
        assert_eq!(resolution.order, ["example_mod", "dependent"]);
        assert_eq!(resolution.missing_required.len(), 1);
        assert_eq!(resolution.missing_required[0].dependency, "missing_lib");
        assert_eq!(resolution.conflicts[0].relation, "conflicts");

        let mut a = Metadata::parse(METADATA_JSON).unwrap();
        let mut b = a.clone();
        a.depends = BTreeMap::from([("second".into(), Value::String("*".into()))]);
        b.id = "second".into();
        b.depends = BTreeMap::from([("example_mod".into(), Value::String("*".into()))]);
        let cyclic = resolve_required(&[a, b]);
        assert_eq!(cyclic.cycles.len(), 1);
        assert_eq!(cyclic.cycles[0], ["example_mod", "second", "example_mod"]);
    }

    #[test]
    fn checks_dependency_version_ranges_and_platform_versions() {
        assert!(requirement_matches("1.21.4", &Value::String(">=1.21".into())));
        assert!(!requirement_matches("1.20.1", &Value::String(">=1.21".into())));
        assert!(requirement_matches("1.20.1", &Value::Array(vec![
            Value::String(">=1.20".into()), Value::String(">=1.21".into())
        ])));
        let mut mod_a = Metadata::parse(METADATA_JSON).unwrap();
        mod_a.depends = BTreeMap::from([
            ("minecraft".into(), Value::String(">=1.22".into())),
            ("library".into(), Value::String("^2.0".into())),
        ]);
        let mut library = mod_a.clone();
        library.id = "library".into();
        library.version = "1.5.0".into();
        library.depends.clear();
        library.recommends.clear();
        library.suggests.clear();
        library.conflicts.clear();
        let platform = BTreeMap::from([("minecraft".into(), "1.21.4".into())]);
        let result = resolve_with_platform(&[mod_a, library], &platform);
        assert_eq!(result.incompatible_required.len(), 2);
        assert!(result.incompatible_required.iter().any(|v| v.platform));
    }

    #[test]
    fn extracts_only_declared_nested_jars_and_refuses_existing_destination() {
        let dir = std::env::temp_dir().join(format!("fabric-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let jar_path = dir.join("parent.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar_path).unwrap());
        zip.start_file(METADATA, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(METADATA_JSON.as_bytes()).unwrap();
        zip.start_file("META-INF/jars/library.jar", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"nested jar bytes").unwrap();
        zip.start_file("unlisted.jar", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"must not extract").unwrap();
        zip.finish().unwrap();

        let metadata = Metadata::from_jar(&jar_path).unwrap();
        let destination = dir.join("nested");
        let extracted = metadata.extract_nested_jars(&jar_path, &destination).unwrap();
        assert_eq!(extracted.len(), 1);
        assert_eq!(std::fs::read(&extracted[0]).unwrap(), b"nested jar bytes");
        assert!(!destination.join("unlisted.jar").exists());
        assert!(metadata.extract_nested_jars(&jar_path, &destination).is_err());
        std::fs::remove_dir_all(dir).unwrap();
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
