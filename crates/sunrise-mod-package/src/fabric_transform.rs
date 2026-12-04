//! Read-only preflight for Fabric Mixin configuration and access-widener files.
//! This validates metadata and records transformations; it does not apply bytecode patches.
use serde_json::Value;
use std::{collections::BTreeSet, io::Read, path::Path};

const MAX_AUXILIARY: u64 = 2 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixinConfig {
    pub path: String,
    pub package: String,
    pub required: bool,
    pub min_version: Option<String>,
    pub compatibility_level: Option<String>,
    pub refmap: Option<String>,
    pub plugin: Option<String>,
    pub common: Vec<String>,
    pub client: Vec<String>,
    pub server: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessWidener {
    pub version: u8,
    pub namespace: String,
    pub entries: Vec<AccessRule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessRule {
    pub access: String,
    pub target: String,
    pub member: Option<String>,
    pub descriptor: Option<String>,
}

pub fn read_mixin_configs(jar_path: &Path, declarations: &[Value]) -> Result<Vec<MixinConfig>, String> {
    let file = std::fs::File::open(jar_path).map_err(|e| format!("{}: {e}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for declaration in declarations {
        let (path, required) = match declaration {
            Value::String(path) => (path.as_str(), true),
            Value::Object(object) => {
                let path = object.get("config").and_then(Value::as_str)
                    .ok_or("Mixin declaration object has no config path")?;
                let required = object.get("required").and_then(Value::as_bool).unwrap_or(true);
                (path, required)
            }
            _ => return Err("Mixin declaration must be a path or object".into()),
        };
        validate_archive_path(path)?;
        if !seen.insert(path.to_owned()) {
            return Err(format!("duplicate Mixin config {path}"));
        }
        let mut entry = match archive.by_name(path) {
            Ok(entry) => entry,
            Err(_) => return Err(format!("Mixin config {path} is missing from the JAR")),
        };
        if entry.size() > MAX_AUXILIARY {
            return Err(format!("Mixin config {path} exceeds the size limit"));
        }
        let mut text = String::new();
        entry.take(MAX_AUXILIARY + 1).read_to_string(&mut text)
            .map_err(|e| format!("Mixin config {path}: {e}"))?;
        if text.len() as u64 > MAX_AUXILIARY {
            return Err(format!("Mixin config {path} exceeds the size limit"));
        }
        result.push(parse_mixin_config(path, required, &text)?);
    }
    Ok(result)
}

pub fn parse_mixin_config(path: &str, required: bool, text: &str) -> Result<MixinConfig, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("Mixin config {path}: {e}"))?;
    let object = value.as_object().ok_or("Mixin config root must be an object")?;
    let package = object.get("package").and_then(Value::as_str).unwrap_or("");
    if !package.is_empty() && !valid_class_path(package) {
        return Err(format!("Mixin config {path}: invalid package"));
    }
    let read_classes = |key: &str| -> Result<Vec<String>, String> {
        let Some(value) = object.get(key) else { return Ok(Vec::new()); };
        let values = value.as_array().ok_or_else(|| format!("Mixin config {path}: {key} must be an array"))?;
        values.iter().map(|value| {
            let name = value.as_str().ok_or_else(|| format!("Mixin config {path}: {key} entries must be strings"))?;
            if !valid_class_path(name) {
                return Err(format!("Mixin config {path}: invalid class name {name:?}"));
            }
            Ok(if package.is_empty() { name.to_owned() } else { format!("{package}.{name}") })
        }).collect()
    };
    let optional_string = |key: &str| -> Result<Option<String>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.clone())),
            _ => Err(format!("Mixin config {path}: {key} must be a non-empty string")),
        }
    };
    Ok(MixinConfig {
        path: path.to_owned(),
        package: package.to_owned(),
        required,
        min_version: optional_string("minVersion")?,
        compatibility_level: optional_string("compatibilityLevel")?,
        refmap: optional_string("refmap")?,
        plugin: optional_string("plugin")?,
        common: read_classes("mixins")?,
        client: read_classes("client")?,
        server: read_classes("server")?,
    })
}

pub fn read_access_widener(jar_path: &Path, path: &str) -> Result<AccessWidener, String> {
    validate_archive_path(path)?;
    let file = std::fs::File::open(jar_path).map_err(|e| format!("{}: {e}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut entry = archive.by_name(path).map_err(|_| format!("access widener {path} is missing"))?;
    if entry.size() > MAX_AUXILIARY {
        return Err(format!("access widener {path} exceeds the size limit"));
    }
    let mut text = String::new();
    entry.take(MAX_AUXILIARY + 1).read_to_string(&mut text)
        .map_err(|e| format!("access widener {path}: {e}"))?;
    if text.len() as u64 > MAX_AUXILIARY {
        return Err(format!("access widener {path} exceeds the size limit"));
    }
    parse_access_widener(&text)
}

pub fn parse_access_widener(text: &str) -> Result<AccessWidener, String> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
    let header = lines.next().ok_or("access widener header is missing")?;
    let mut parts = header.split_whitespace();
    if parts.next() != Some("accessWidener") {
        return Err("invalid access widener header".into());
    }
    let version = match parts.next() {
        Some("v1") => 1,
        Some("v2") => 2,
        _ => return Err("unsupported access widener version".into()),
    };
    let namespace = parts.next().ok_or("access widener namespace is missing")?;
    if parts.next().is_some() || !matches!(namespace, "named" | "intermediary" | "official") {
        return Err("invalid access widener namespace".into());
    }
    let mut entries = Vec::new();
    for (index, line) in lines.enumerate() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 || fields.len() > 5 {
            return Err(format!("invalid access widener entry on line {}", index + 2));
        }
        let access = fields[0];
        let target = fields[1];
        let class = fields[2];
        if !matches!(access, "accessible" | "extendable" | "mutable" | "transitive-accessible" | "transitive-extendable" | "transitive-mutable")
            || !matches!(target, "class" | "method" | "field")
            || !valid_internal_name(class)
        {
            return Err(format!("invalid access widener entry on line {}", index + 2));
        }
        let (member, descriptor) = match target {
            "class" if fields.len() == 3 => (None, None),
            "method" | "field" if fields.len() == 5 && valid_member(fields[3]) && fields[4].starts_with('(') == (target == "method") => {
                (Some(fields[3].to_owned()), Some(fields[4].to_owned()))
            }
            _ => return Err(format!("invalid access widener member on line {}", index + 2)),
        };
        entries.push(AccessRule { access: access.into(), target: target.into(), member, descriptor });
    }
    Ok(AccessWidener { version, namespace: namespace.into(), entries })
}

fn validate_archive_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains(':')
        || path.bytes().any(|b| b.is_ascii_control())
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(format!("unsafe archive path {path:?}"));
    }
    Ok(())
}

fn valid_class_path(path: &str) -> bool {
    path.split('.').all(|part| valid_member(part))
}

fn valid_internal_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('/') && !name.ends_with('/')
        && !name.split('/').any(|part| !valid_member(part))
}

fn valid_member(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mixin_configs_with_common_client_and_server_entries() {
        let config = parse_mixin_config("example.mixins.json", true, r#"{
            "package":"example.mixin",
            "minVersion":"0.8",
            "compatibilityLevel":"JAVA_21",
            "refmap":"example.refmap.json",
            "mixins":["CommonMixin"],
            "client":["ClientMixin"],
            "server":["ServerMixin"]
        }"#).unwrap();
        assert_eq!(config.common, ["example.mixin.CommonMixin"]);
        assert_eq!(config.client, ["example.mixin.ClientMixin"]);
        assert_eq!(config.server, ["example.mixin.ServerMixin"]);
        assert!(config.required);
    }

    #[test]
    fn parses_access_widener_header_and_rules() {
        let access = parse_access_widener("accessWidener v2 named\naccessible class net/minecraft/Foo\nextendable method net/minecraft/Foo bar ()V\n").unwrap();
        assert_eq!(access.version, 2);
        assert_eq!(access.namespace, "named");
        assert_eq!(access.entries.len(), 2);
    }

    #[test]
    fn rejects_traversal_and_invalid_access_widener_rules() {
        assert!(parse_mixin_config("../escape", true, r#"{"package":"x","mixins":["../Bad"]}"#).is_err());
        assert!(parse_access_widener("accessWidener v2 named\naccessible class ../Escape\n").is_err());
    }
}
