//! Safe reader for Modrinth's `.mrpack` archive format.
//!
//! This module validates manifests, checksums, paths and archive overrides. The Android
//! import workflow owns network downloads, profile staging and activation; this parser
//! never makes network requests or executes Java mod code.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Read,
    path::Path,
};

pub const MANIFEST: &str = "modrinth.index.json";
const MAX_MANIFEST: u64 = 4 << 20;
const MAX_FILE: u64 = 64 << 20;
const MAX_MOD_FILE: u64 = 512 << 20;
const MAX_MOD_TOTAL: u64 = 4 << 30;
const MAX_TOTAL: u64 = 512 << 20;
const MAX_FILES: usize = 20_000;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModFile {
    pub path: String,
    pub hashes: Hashes,
    pub env: Option<Environment>,
    pub downloads: Vec<String>,
    #[serde(rename = "fileSize")]
    pub file_size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Hashes {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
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
        if !manifest.dependencies.get("minecraft").is_some_and(|v| !v.trim().is_empty()) {
            return Err(format!("{MANIFEST}: missing Minecraft dependency"));
        }
        let mut paths = HashSet::with_capacity(manifest.files.len());
        let mut total_size = 0u64;
        for file in &manifest.files {
            validate_relative_path(&file.path)?;
            if !paths.insert(file.path.to_ascii_lowercase()) {
                return Err(format!("{MANIFEST}: duplicate file path {}", file.path));
            }
            if file.file_size > MAX_MOD_FILE {
                return Err(format!("{} exceeds the per-mod size limit", file.path));
            }
            total_size = total_size.checked_add(file.file_size).ok_or("modpack size overflow")?;
            if total_size > MAX_MOD_TOTAL {
                return Err(format!("{MANIFEST}: mod downloads exceed the total size limit"));
            }
            let sha1_ok = file.hashes.sha1.as_deref().is_some_and(valid_hex::<40>);
            let sha512_ok = file.hashes.sha512.as_deref().is_some_and(valid_hex::<128>);
            let invalid_sha1 = file.hashes.sha1.as_deref().is_some_and(|hash| !valid_hex::<40>(hash));
            let invalid_sha512 = file.hashes.sha512.as_deref().is_some_and(|hash| !valid_hex::<128>(hash));
            if (!sha1_ok && !sha512_ok) || invalid_sha1 || invalid_sha512 {
                return Err(format!(
                    "{} must provide valid SHA-1/SHA-512 hashes when present, and at least one hash",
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
        let mut manifest_index = None;
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index).map_err(|e| e.to_string())?;
            if entry.name().map_err(|e| e.to_string())? == MANIFEST {
                if manifest_index.replace(index).is_some() {
                    return Err(format!("{MANIFEST}: appears more than once"));
                }
            }
        }
        let manifest_index = manifest_index.ok_or_else(|| format!("{MANIFEST}: missing"))?;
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
        if text.len() as u64 > MAX_MANIFEST {
            return Err(format!("{MANIFEST}: exceeds the manifest size limit"));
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
            if overrides.len() >= MAX_FILES {
                return Err("too many override files".into());
            }
            overrides.push(relative.to_owned());
        }
        overrides.sort();
        if overrides.windows(2).any(|pair| pair[0].eq_ignore_ascii_case(&pair[1])) {
            return Err("overrides contain duplicate paths".into());
        }
        Ok(Self { manifest, overrides })
    }
    /// Extracts pack overrides into an isolated profile directory. Files are inflated and CRC
    /// checked in a staging directory first; existing files are backed up and restored if a
    /// later placement fails. The caller owns profile creation and mod-file downloads.
    pub fn extract_overrides(path: &Path, profile: &Path) -> Result<Vec<std::path::PathBuf>, String> {
        let pack = Self::read(path)?;
        if pack.overrides.is_empty() {
            return Ok(Vec::new());
        }
        for name in &pack.overrides {
            check_destination(profile, name)?;
        }
        std::fs::create_dir_all(profile).map_err(|e| format!("{}: {e}", profile.display()))?;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let stage = profile.join(format!(".mrpack-import-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&stage).map_err(|e| format!("{}: {e}", stage.display()))?;
        let result = (|| {
            let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
            let mut total = 0u64;
            for (index, name) in pack.overrides.iter().enumerate() {
                let mut entry = zip.by_name(&format!("overrides/{name}"))
                    .map_err(|e| format!("{name}: {e}"))?;
                let staged = stage.join(index.to_string());
                let mut output = std::fs::File::create(&staged)
                    .map_err(|e| format!("{}: {e}", staged.display()))?;
                let copied = std::io::copy(&mut (&mut entry).take(MAX_FILE + 1), &mut output)
                    .map_err(|e| format!("{name}: {e}"))?;
                if copied > MAX_FILE {
                    return Err(format!("{name} exceeds the per-file size limit"));
                }
                total = total.checked_add(copied).ok_or("override size overflow")?;
                if total > MAX_TOTAL {
                    return Err("overrides exceed the total size limit".into());
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(error);
        }

        let backup_dir = stage.join("backup");
        std::fs::create_dir(&backup_dir).map_err(|e| format!("{}: {e}", backup_dir.display()))?;
        let mut placed: Vec<(std::path::PathBuf, Option<std::path::PathBuf>)> = Vec::new();
        for (index, name) in pack.overrides.iter().enumerate() {
            let target = profile.join(name);
            if let Some(parent) = target.parent() {
                if let Err(error) = std::fs::create_dir_all(parent) {
                    let restored = rollback_overrides(&placed);
                    if restored { let _ = std::fs::remove_dir_all(&stage); }
                    return Err(if restored {
                        format!("{}: {error}", parent.display())
                    } else {
                        format!("{}: {error}; recovery files kept at {}", parent.display(), stage.display())
                    });
                }
            }
            let backup = backup_dir.join(index.to_string());
            let had_original = match std::fs::symlink_metadata(&target) {
                Ok(meta) if meta.is_file() => {
                    if let Err(error) = std::fs::rename(&target, &backup) {
                        let restored = rollback_overrides(&placed);
                        if restored { let _ = std::fs::remove_dir_all(&stage); }
                        return Err(if restored {
                            format!("{}: {error}", target.display())
                        } else {
                            format!("{}: {error}; recovery files kept at {}", target.display(), stage.display())
                        });
                    }
                    true
                }
                Ok(_) => {
                    let restored = rollback_overrides(&placed);
                    if restored { let _ = std::fs::remove_dir_all(&stage); }
                    return Err(if restored {
                        format!("{}: destination is not a plain file", target.display())
                    } else {
                        format!("{}: destination is not a plain file; recovery files kept at {}", target.display(), stage.display())
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => {
                    let restored = rollback_overrides(&placed);
                    if restored { let _ = std::fs::remove_dir_all(&stage); }
                    return Err(if restored {
                        format!("{}: {error}", target.display())
                    } else {
                        format!("{}: {error}; recovery files kept at {}", target.display(), stage.display())
                    });
                }
            };
            let staged = stage.join(index.to_string());
            if let Err(error) = std::fs::rename(&staged, &target) {
                let current_restored = !had_original || std::fs::rename(&backup, &target).is_ok();
                let earlier_restored = rollback_overrides(&placed);
                if current_restored && earlier_restored {
                    let _ = std::fs::remove_dir_all(&stage);
                }
                return Err(if current_restored && earlier_restored {
                    format!("{}: {error}", target.display())
                } else {
                    format!("{}: {error}; recovery files kept at {}", target.display(), stage.display())
                });
            }
            placed.push((target, had_original.then_some(backup)));
        }
        let installed = placed.iter().map(|(target, _)| target.clone()).collect();
        std::fs::remove_dir_all(&stage).map_err(|e| format!("{}: {e}", stage.display()))?;
        Ok(installed)
    }

}


/// Refuses to write through a symlink or replace a directory in the selected profile.
fn check_destination(profile: &Path, relative: &str) -> Result<(), String> {
    let mut at = profile.to_path_buf();
    let parts: Vec<&str> = relative.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        at.push(part);
        let meta = match std::fs::symlink_metadata(&at) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("{}: {error}", at.display())),
        };
        if meta.file_type().is_symlink() {
            return Err(format!("{}: destination passes through a symbolic link", at.display()));
        }
        if index + 1 < parts.len() && !meta.is_dir() {
            return Err(format!("{}: expected a directory", at.display()));
        }
        if index + 1 == parts.len() && !meta.is_file() {
            return Err(format!("{}: destination is not a plain file", at.display()));
        }
    }
    Ok(())
}

/// Restores already-replaced destinations in reverse order.
fn rollback_overrides(placed: &[(std::path::PathBuf, Option<std::path::PathBuf>)]) -> bool {
    let mut restored = true;
    for (target, backup) in placed.iter().rev() {
        let result = match backup {
            Some(backup) => std::fs::rename(backup, target),
            None => std::fs::remove_file(target),
        };
        restored &= result.is_ok();
    }
    restored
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
      }],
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
    fn extracts_overrides_into_the_selected_profile() {
        let dir = std::env::temp_dir().join(format!("mrpack-extract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive_path = dir.join("test.mrpack");
        archive(&archive_path, &[
            (MANIFEST, INDEX.as_bytes()),
            ("overrides/config/example.json", b"{\"new\":true}"),
            ("overrides/options.txt", b"new-options"),
        ]);
        let profile = dir.join("profiles/test-pack");
        std::fs::create_dir_all(profile.join("config")).unwrap();
        std::fs::write(profile.join("config/example.json"), b"{\"old\":true}").unwrap();
        let installed = Modpack::extract_overrides(&archive_path, &profile).unwrap();
        assert_eq!(installed.len(), 2);
        assert_eq!(
            std::fs::read(profile.join("config/example.json")).unwrap(),
            b"{\"new\":true}"
        );
        assert_eq!(
            std::fs::read(profile.join("options.txt")).unwrap(),
            b"new-options"
        );
        assert!(!std::fs::read_dir(&profile).unwrap().any(|entry| {
            entry.unwrap().file_name().to_string_lossy().starts_with(".mrpack-import-")
        }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_duplicate_archive_manifests() {
        let dir = std::env::temp_dir().join(format!("mrpack-duplicate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("duplicate.mrpack");
        // ZipWriter refuses duplicate names, so create two equal-length names and patch the
        // second local-header and central-directory names to reproduce a hostile archive.
        let alternate = "modrinth.index.jsox";
        assert_eq!(alternate.len(), MANIFEST.len());
        archive(&path, &[(MANIFEST, INDEX.as_bytes()), (alternate, INDEX.as_bytes())]);
        let mut bytes = std::fs::read(&path).unwrap();
        let mut replacements = 0;
        for offset in 0..=bytes.len() - alternate.len() {
            if &bytes[offset..offset + alternate.len()] == alternate.as_bytes() {
                bytes[offset..offset + alternate.len()].copy_from_slice(MANIFEST.as_bytes());
                replacements += 1;
            }
        }
        assert_eq!(replacements, 2);
        std::fs::write(&path, bytes).unwrap();
        assert!(Modpack::read(&path).unwrap_err().contains("more than once"));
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
            "      }],",
            "      }, { \"path\": \"mods/example.jar\", \"hashes\": {\"sha1\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}, \"downloads\": [\"https://cdn.modrinth.com/duplicate.jar\"], \"fileSize\": 1 }],",
        );
        assert!(Manifest::parse(&duplicate).unwrap_err().contains("duplicate file path"));
    }
}
