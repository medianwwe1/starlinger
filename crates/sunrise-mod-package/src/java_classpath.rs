//! Deterministic Java classpath and Fabric lifecycle plan.
//!
//! This is the hand-off contract for a future JVM/ART guest. It resolves and validates
//! everything the guest needs before launch, but deliberately does not claim to execute Java.
use crate::fabric::{resolve_with_platform, EntryPoint, Metadata};
use serde::Serialize;
use std::{collections::{BTreeMap, BTreeSet}, fs, path::{Component, Path}};

#[derive(Clone, Debug, PartialEq)]
pub struct ModArtifact {
    pub id: String,
    pub version: String,
    pub jar: String,
    pub nested_jars: Vec<String>,
    pub metadata: Metadata,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ClassPathEntry { pub mod_id: String, pub path: String, pub nested: bool }
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PlannedEntrypoint { pub mod_id: String, pub key: String, pub class: String, pub adapter: Option<String>, pub order: usize }
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct PlannedMixin { pub mod_id: String, pub declaration: serde_json::Value }
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PlannedAccessWidener { pub mod_id: String, pub jar: String, pub path: String }
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ClasspathPlan {
    pub schema_version: u32,
    pub game_version: String,
    pub loader: String,
    pub mod_order: Vec<String>,
    pub classpath: Vec<ClassPathEntry>,
    pub entrypoints: Vec<PlannedEntrypoint>,
    pub mixins: Vec<PlannedMixin>,
    pub access_wideners: Vec<PlannedAccessWidener>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    DuplicateMod(String), ArtifactIdentity(String), UnsafePath(String), MissingRequired(String),
    IncompatibleRequired(String), Conflicts(String), DependencyCycle(String),
    UnsupportedEnvironment(String), MissingArtifact(String),
}
impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateMod(id) => write!(f, "duplicate Fabric mod id: {id}"),
            Self::ArtifactIdentity(id) => write!(f, "JAR and fabric.mod.json identity mismatch: {id}"),
            Self::UnsafePath(path) => write!(f, "unsafe classpath path: {path}"),
            Self::MissingRequired(id) => write!(f, "missing required Fabric dependency: {id}"),
            Self::IncompatibleRequired(id) => write!(f, "incompatible Fabric dependency version: {id}"),
            Self::Conflicts(id) => write!(f, "Fabric mod conflict: {id}"),
            Self::DependencyCycle(id) => write!(f, "Fabric dependency cycle: {id}"),
            Self::UnsupportedEnvironment(id) => write!(f, "Fabric mod is not available on the client: {id}"),
            Self::MissingArtifact(path) => write!(f, "Fabric profile artifact is missing or unsafe: {path}"),
        }
    }
}
impl std::error::Error for PlanError {}

fn safe_profile_path(path: &str) -> bool {
    !path.is_empty() && !path.starts_with('/') && !path.contains('\\') && !path.contains(':')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && path.bytes().all(|b| !b.is_ascii_control())
}

/// Convert a filesystem path below the profile root to a portable slash-separated path.
fn profile_path(root: &Path, path: &Path) -> Result<String, PlanError> {
    let relative = path.strip_prefix(root).map_err(|_| PlanError::UnsafePath(path.display().to_string()))?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(value) => parts.push(value.to_str().ok_or_else(|| PlanError::UnsafePath(path.display().to_string()))?),
            _ => return Err(PlanError::UnsafePath(path.display().to_string())),
        }
    }
    let value = parts.join("/");
    if safe_profile_path(&value) { Ok(value) } else { Err(PlanError::UnsafePath(value)) }
}

/// Read installed Java mods, validating each JAR against its saved metadata record.
pub fn discover_mod_artifacts(profile_root: &Path) -> Result<Vec<ModArtifact>, PlanError> {
    let directory = profile_root.join("java-mods");
    let mut sidecars = Vec::new();
    match fs::read_dir(&directory) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|e| PlanError::MissingArtifact(e.to_string()))?;
                let path = entry.path();
                let kind = fs::symlink_metadata(&path).map_err(|e| PlanError::MissingArtifact(format!("{}: {e}", path.display())))?.file_type();
                if !kind.is_file() || kind.is_symlink() { continue; }
                if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".fabric.json")) {
                    sidecars.push(path);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(PlanError::MissingArtifact(format!("{}: {error}", directory.display()))),
    }
    sidecars.sort();
    let mut artifacts = Vec::new();
    for sidecar in sidecars {
        let sidecar_name = sidecar.file_name().and_then(|n| n.to_str()).ok_or_else(|| PlanError::MissingArtifact(sidecar.display().to_string()))?;
        let stem = sidecar_name.strip_suffix(".fabric.json").ok_or_else(|| PlanError::MissingArtifact(sidecar.display().to_string()))?;
        let jar = directory.join(format!("{stem}.jar"));
        let jar_kind = fs::symlink_metadata(&jar).map_err(|e| PlanError::MissingArtifact(format!("{}: {e}", jar.display())))?.file_type();
        if !jar_kind.is_file() || jar_kind.is_symlink() { return Err(PlanError::MissingArtifact(jar.display().to_string())); }
        let raw = fs::read_to_string(&sidecar).map_err(|e| PlanError::MissingArtifact(format!("{}: {e}", sidecar.display())))?;
        let metadata = Metadata::parse(&raw).map_err(PlanError::MissingArtifact)?;
        let jar_metadata = Metadata::from_jar(&jar).map_err(PlanError::MissingArtifact)?;
        if metadata != jar_metadata { return Err(PlanError::ArtifactIdentity(metadata.id)); }
        let nested_root = directory.join(format!("{stem}.libraries"));
        let mut nested_jars = Vec::new();
        for nested in &metadata.jars {
            let path = nested_root.join(&nested.file);
            let kind = fs::symlink_metadata(&path).map_err(|e| PlanError::MissingArtifact(format!("{}: {e}", path.display())))?.file_type();
            if !kind.is_file() || kind.is_symlink() { return Err(PlanError::MissingArtifact(path.display().to_string())); }
            nested_jars.push(profile_path(profile_root, &path)?);
        }
        artifacts.push(ModArtifact {
            id: metadata.id.clone(), version: metadata.version.clone(),
            jar: profile_path(profile_root, &jar)?, nested_jars, metadata,
        });
    }
    // Modrinth .mrpack profiles keep their original Fabric JARs in the standard `mods/` folder.
    // They do not have the importer's sidecar records; read each JAR's own manifest instead.
    let mod_directory = profile_root.join("mods");
    match fs::read_dir(&mod_directory) {
        Ok(entries) => {
            let mut jars = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|e| PlanError::MissingArtifact(e.to_string()))?;
                let path = entry.path();
                let kind = fs::symlink_metadata(&path)
                    .map_err(|e| PlanError::MissingArtifact(format!("{}: {e}", path.display())))?
                    .file_type();
                if kind.is_file()
                    && !kind.is_symlink()
                    && path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("jar"))
                {
                    jars.push(path);
                }
            }
            jars.sort();
            for jar in jars {
                let metadata = Metadata::from_jar(&jar).map_err(PlanError::MissingArtifact)?;
                artifacts.push(ModArtifact {
                    id: metadata.id.clone(),
                    version: metadata.version.clone(),
                    jar: profile_path(profile_root, &jar)?,
                    // Fabric Loader extracts and loads nested jars from the original archive.
                    nested_jars: Vec::new(),
                    metadata,
                });
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(PlanError::MissingArtifact(format!("{}: {error}", mod_directory.display()))),
    }
    Ok(artifacts)
}

/// Resolve installed mods and produce a deterministic guest-launch plan.
pub fn build_classpath_plan(artifacts: &[ModArtifact], game_version: &str, loader_version: &str, java_version: &str) -> Result<ClasspathPlan, PlanError> {
    let mut seen = BTreeSet::new();
    for artifact in artifacts {
        if !seen.insert(artifact.id.as_str()) { return Err(PlanError::DuplicateMod(artifact.id.clone())); }
        if artifact.id != artifact.metadata.id || artifact.version != artifact.metadata.version {
            return Err(PlanError::ArtifactIdentity(artifact.id.clone()));
        }
        if !safe_profile_path(&artifact.jar) { return Err(PlanError::UnsafePath(artifact.jar.clone())); }
        for path in &artifact.nested_jars {
            if !safe_profile_path(path) { return Err(PlanError::UnsafePath(path.clone())); }
        }
        if artifact.metadata.environment.as_deref() == Some("server") {
            return Err(PlanError::UnsupportedEnvironment(artifact.id.clone()));
        }
        if let Some(path) = &artifact.metadata.access_widener {
            if !safe_profile_path(path) { return Err(PlanError::UnsafePath(path.clone())); }
        }
    }
    let metadata: Vec<Metadata> = artifacts.iter().map(|a| a.metadata.clone()).collect();
    let platform = BTreeMap::from([
        ("minecraft".to_owned(), game_version.to_owned()),
        ("fabricloader".to_owned(), loader_version.to_owned()),
        ("java".to_owned(), java_version.to_owned()),
    ]);
    let resolution = resolve_with_platform(&metadata, &platform);
    if let Some(id) = resolution.duplicate_ids.first() { return Err(PlanError::DuplicateMod(id.clone())); }
    if let Some(issue) = resolution.missing_required.first() {
        return Err(PlanError::MissingRequired(format!("{} requires {}", issue.owner, issue.dependency)));
    }
    if let Some(issue) = resolution.incompatible_required.first() {
        return Err(PlanError::IncompatibleRequired(format!("{} requires {} {}, installed {}", issue.owner, issue.dependency, issue.requirement, issue.installed)));
    }
    if let Some(issue) = resolution.conflicts.first() {
        return Err(PlanError::Conflicts(format!("{} {} {}", issue.owner, issue.relation, issue.dependency)));
    }
    if let Some(cycle) = resolution.cycles.first() { return Err(PlanError::DependencyCycle(cycle.join(" -> "))); }

    let by_id: BTreeMap<&str, &ModArtifact> = artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut classpath = Vec::new();
    let mut entrypoints = Vec::new();
    let mut mixins = Vec::new();
    let mut access_wideners = Vec::new();
    let mut paths = BTreeSet::new();
    for id in &resolution.order {
        let artifact = by_id.get(id.as_str()).expect("resolver order contains installed mods");
        if paths.insert(artifact.jar.clone()) {
            classpath.push(ClassPathEntry { mod_id: id.clone(), path: artifact.jar.clone(), nested: false });
        }
        for nested in &artifact.nested_jars {
            if paths.insert(nested.clone()) {
                classpath.push(ClassPathEntry { mod_id: id.clone(), path: nested.clone(), nested: true });
            }
        }
        let mut keys: Vec<_> = artifact.metadata.entrypoints.iter().collect();
        keys.sort_by(|a, b| a.0.cmp(b.0));
        for (key, values) in keys {
            for value in values {
                let (class, adapter) = match value {
                    EntryPoint::Class(class) => (class.clone(), None),
                    EntryPoint::Adapter { value, adapter } => (value.clone(), adapter.clone()),
                };
                let order = entrypoints.len();
                entrypoints.push(PlannedEntrypoint { mod_id: id.clone(), key: key.clone(), class, adapter, order });
            }
        }
        for declaration in &artifact.metadata.mixins {
            mixins.push(PlannedMixin { mod_id: id.clone(), declaration: declaration.clone() });
        }
        if let Some(path) = &artifact.metadata.access_widener {
            access_wideners.push(PlannedAccessWidener { mod_id: id.clone(), jar: artifact.jar.clone(), path: path.clone() });
        }
    }
    Ok(ClasspathPlan {
        schema_version: 1, game_version: game_version.to_owned(),
        loader: format!("fabric-loader:{loader_version}"), mod_order: resolution.order,
        classpath, entrypoints, mixins, access_wideners,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn artifact(id: &str, version: &str, depends: &str, entrypoint: &str) -> ModArtifact {
        let json = format!(r#"{{"schemaVersion":1,"id":"{id}","version":"{version}","entrypoints":{{"main":["{entrypoint}"]}},"depends":{{{depends}}}}}"#);
        let metadata = Metadata::parse(&json).unwrap();
        ModArtifact { id: id.into(), version: version.into(), jar: format!("mods/{id}.jar"),
            nested_jars: vec![format!("mods/{id}.libraries/lib.jar")], metadata }
    }
    #[test]
    fn discovers_saved_jar_metadata_and_nested_libraries() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("fabric-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mods = root.join("java-mods");
        std::fs::create_dir_all(&mods).unwrap();
        let metadata = r#"{"schemaVersion":1,"id":"example","version":"1.0.0","jars":[{"file":"META-INF/jars/extra.jar"}]}"#;
        let jar = mods.join("example.jar");
        let mut archive = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        archive.start_file(crate::fabric::METADATA, zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(metadata.as_bytes()).unwrap();
        archive.start_file("META-INF/jars/extra.jar", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(b"nested").unwrap();
        archive.finish().unwrap();
        std::fs::write(mods.join("example.fabric.json"), metadata).unwrap();
        let nested = mods.join("example.libraries/META-INF/jars/extra.jar");
        std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
        std::fs::write(&nested, b"nested").unwrap();
        let found = discover_mod_artifacts(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].jar, "java-mods/example.jar");
        assert_eq!(found[0].nested_jars, ["java-mods/example.libraries/META-INF/jars/extra.jar"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovers_original_jars_in_an_imported_mrpack_profile() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("fabric-mrpack-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mods = root.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        let jar = mods.join("betterend.jar");
        let metadata = r#"{"schemaVersion":1,"id":"betterend","version":"26.302.2","depends":{"minecraft":"26.3","fabricloader":">=0.20.1","fabric-api":"*","bclib":"*","wover":"*"}}"#;
        let mut archive = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        archive.start_file(crate::fabric::METADATA, zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(metadata.as_bytes()).unwrap();
        archive.finish().unwrap();

        let found = discover_mod_artifacts(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "betterend");
        assert_eq!(found[0].version, "26.302.2");
        assert_eq!(found[0].jar, "mods/betterend.jar");
        assert!(found[0].nested_jars.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_dependency_first_classpath_and_entrypoint_order() {
        let library = artifact("library", "2.1.0", r#""minecraft":">=1.21""#, "example.Library");
        let main = artifact("main", "1.0.0", r#""library":"^2.0","minecraft":">=1.21""#, "example.Main");
        let plan = build_classpath_plan(&[main, library], "1.21.4", "0.16.0", "21").unwrap();
        assert_eq!(plan.mod_order, ["library", "main"]);
        assert_eq!(plan.classpath[0].mod_id, "library");
        assert!(plan.classpath[1].nested);
        assert_eq!(plan.entrypoints[0].class, "example.Library");
        assert_eq!(plan.entrypoints[1].class, "example.Main");
    }
    #[test]
    fn rejects_missing_dependencies_and_unsafe_paths() {
        let missing = artifact("main", "1.0.0", r#""missing":"*""#, "example.Main");
        assert!(matches!(build_classpath_plan(&[missing], "1.21.4", "0.16.0", "21"), Err(PlanError::MissingRequired(_))));
        let mut unsafe_mod = artifact("safe", "1.0.0", "", "example.Safe");
        unsafe_mod.jar = "../outside.jar".into();
        assert!(matches!(build_classpath_plan(&[unsafe_mod], "1.21.4", "0.16.0", "21"), Err(PlanError::UnsafePath(_))));
    }
}
