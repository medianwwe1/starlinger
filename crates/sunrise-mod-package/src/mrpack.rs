//! Safe reader for Modrinth's `.mrpack` archive format.
//!
//! This module validates the manifest and archive layout only. It deliberately does not
//! download mod files or install them into a live game directory; callers must resolve
//! dependencies and stage a profile before committing an installation.
use serde::Deserialize;
use std::{
    collections::HashSet,
    io::Read,
    path::Path,
};

pub const MANIFEST: &str = "modrinth.index.json";
const MAX_MANIFEST: u64 = 4 << 20;
const MAX_FILE: u64 = 64 << 20;
const MAX_TOTAL: u64 = 512 << 20;
const MAX_FILES: usize = 20_000;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(rename = "formatVersion")]
    pub format_version: u32,
    pub game: String,
    #[serde(rename = "versionId")]
    pub version_id: String,
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub files: Vec<ModFile>,
    #[serde(default)]
    pub dependencies: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModFile {
    pub path: String,
    pub hashes: Hashes,
    pub env: Option<Environment>,
    pub downloads: Vec<String>,
    #[serde(rename = "fileSize")]
    pub file_size: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Hashes {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub client: Option<String>,
    pub server: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Modpack {
    pub manifest: Manifest,
    /// Relative paths found under `overrides/`, in sorted order.
    pub overrides: Vec<String>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let manifest: Self =
            serde_json::from_str(text).map_err(|e| format!("{MANIFEST}: {e}"))?;
        if manifest.format_version != 1 {
            return Err(format!(
                "{MANIFEST}: formatVersion {}; only version 1 is supported",
                manifest.format_version
            ));
        }
        if manifest.game != "minecraft" {
            return Err(format!(
                "{MANIFEST}: game {:?} is not Minecraft",
                manifest.game
            ));
        }
        if manifest.name.trim().is_empty() || manifest.version_id.trim().is_empty() {
            return Err(format!("{MANIFEST}: name and versionId must not be empty"));
        }
        if manifest.files.len() > MAX_FILES {
            return Err(format!("{MANIFEST}: too many files"));
        }
        let mut paths = HashSet::with_capacity(manifest.files.len());
        for file in &manifest.files {
            validate_relative_path(&file.path)?;
            if !paths.insert(file.path.to_ascii_lowercase()) {
                return Err(format!("{MANIFEST}: duplicate file path {}", file.path));
            }
            if file.file_size > MAX_FILE {
                return Err(format!("{} exceeds the per-file size limit", file.path));
            }
            let sha1_ok = file.hashes.sha1.as_deref().is_some_and(valid_hex::<40>);
            let sha512_ok = file.hashes.sha512.as_deref().is_some_and(valid_hex::<128>);
            if !sha1_ok && !sha512_ok {
                return Err(format!(
                    "{} must provide a valid SHA-1 or SHA-512 hash",
                    file.path
                ));
            }
            if file.downloads.is_empty()
                || file.downloads.iter().any(|url| {
                    !url.starts_with("https://")
                        || url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
                })
            {
                return Err(format!("{} has no safe HTTPS download URL", file.path));
            }
            if let Some(env) = &file.env {
                for value in [env.client.as_deref(), env.server.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    if !matches!(value, "required" | "optional" | "unsupported") {
                        return Err(format!("{} has an invalid environment value", file.path));
                    }
                }
            }
        }
        for (loader, version) in &manifest.dependencies {
            if loader.trim().is_empty() || version.trim().is_empty() {
                return Err(format!("{MANIFEST}: dependency names and versions must not be empty"));
            }
        }
        Ok(manifest)
    }
}

impl Modpack {
    /// Reads and validates a Modrinth pack without extracting files or making network requests.
    pub fn read(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        let manifest_index = (0..zip.len()).find(|&i| {
            zip.by_index_raw(i)
                .ok()
                .and_then(|entry| entry.name().ok().map(|name| name == MANIFEST))
                .unwrap_or(false)
        }).ok_or_else(|| format!("{MANIFEST}: missing"))?;
        let mut text = String::new();
        {
            let mut entry = zip.by_index(manifest_index).map_err(|e| e.to_string())?;
            if entry.size() > MAX_MANIFEST {
                return Err(format!("{MANIFEST}: exceeds the manifest size limit"));
            }
            entry.take(MAX_MANIFEST + 1)
                .read_to_string(&mut text)
                .map_err(|e| format!("{MANIFEST}: {e}"))?;
        }
        let manifest = Manifest::parse(&text)?;
        let (mut overrides, mut total) = (Vec::new(), 0u64);
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?;
            if name == MANIFEST || entry.is_dir() {
                continue;
            }
            if entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
                return Err(format!("{name}: symbolic links are not allowed"));
            }
            let Some(relative) = name.strip_prefix("overrides/") else {
                return Err(format!("{name}: unexpected file outside {MANIFEST} and overrides/"));
            };
            validate_relative_path(relative)?;
            if entry.size() > MAX_FILE {
                return Err(format!("{name} exceeds the per-file size limit"));
            }
            total = total.checked_add(entry.size()).ok_or("override size overflow")?;
            if total > MAX_TOTAL {
                return Err("overrides exceed the total size limit".into());
            }
            overrides.push(relative.to_owned());
        }
        overrides.sort();
        if overrides.windows(2).any(|pair| pair[0].eq_ignore_ascii_case(&pair[1])) {
            return Err("overrides contain duplicate paths".into());
        }
        Ok(Self { manifest, overrides })
    }
}

fn validate_relative_path(path: &str) -> Result<(), String> {
    let invalid = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.bytes().any(|b| b.is_ascii_control())
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..");
    if invalid {
        return Err(format!("unsafe archive path: {path:?}"));
    }
    Ok(())
}

fn valid_hex<const N: usize>(value: &str) -> bool {
    value.len() == N && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const INDEX: &str = r#"{
      "formatVersion": 1,
      "game": "minecraft",
      "versionId": "test-pack",
      "name": "Test Pack",
      "files": [{
        "path": "mods/example.jar",
        "hashes": {"sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "sha512": null},
        "env": {"client": "required", "server": "unsupported"},
        "downloads": ["https://cdn.modrinth.com/data/example.jar"],
        "fileSize": 12
      }, {\n        "path": "mods/example.jar",\n        "hashes": {"sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},\n        "downloads": ["https://cdn.modrinth.com/duplicate.jar"],\n        "fileSize": 1\n      }],
      "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.0"}
    }"#;

    fn archive(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn parses_manifest_and_lists_overrides() {
        let dir = std::env::temp_dir().join(format!("mrpack-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.mrpack");
        archive(&path, &[
            (MANIFEST, INDEX.as_bytes()),
            ("overrides/config/example.json", b"{}"),
        ]);
        let pack = Modpack::read(&path).unwrap();
        assert_eq!(pack.manifest.files[0].path, "mods/example.jar");
        assert_eq!(pack.overrides, ["config/example.json"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_traversal_and_non_https_downloads() {
        assert!(validate_relative_path("../outside").is_err());
        assert!(validate_relative_path("mods/../../outside.jar").is_err());
        assert!(validate_relative_path("mods\\outside.jar").is_err());
        let unsafe_url = INDEX.replace("https://cdn.modrinth.com", "http://cdn.modrinth.com");
        assert!(Manifest::parse(&unsafe_url).is_err());
    }

    #[test]
    fn refuses_duplicate_manifest_paths() {
        let duplicate = INDEX.replace(
            "    }],",
            "    }, {\n        \"path\": \"mods/example.jar\", \"hashes\": {\"sha1\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}, \"downloads\": [\"https://cdn.modrinth.com/a\"], \"fileSize\": 1\n    }],",
        );
        assert!(Manifest::parse(&duplicate).is_err());
    }
}
