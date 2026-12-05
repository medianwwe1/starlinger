//! Java mods (Fabric, NeoForge, Forge) from the browser (docs/mod-browser.md). Sunrise doesn't
//! run their code; it ports what they carry (blocks, items, recipes, loot, tags, worldgen) with
//! `sunrise-port-pack`. Before a mod is offered for install its jar is downloaded (checked as
//! every download is), carried over and its classes read (`sunrise_port_pack::check`): the
//! verdict (Works, Partly, Doesn't run) and the lists of what ports and what doesn't come from
//! that, and are kept per file so a jar is checked once.
//!
//! Installing copies the carried-over folder mod into `sunrise-mods/<mod id>/` beside
//! `options.txt` and turns it on in `sunrise-mods.txt`, where the game's Options > Mods reads it.
use super::{FileRef, Kind, Project, Source, Support, Version, installed::Entry, pick};
use std::fs;
use std::path::{Path, PathBuf};
use sunrise_port_pack::check::{self, Check, Verdict};

/// Where the checks are kept, under the game folder. Its name changes when the check finds
/// more, so older answers are checked again.
const CHECKS: &str = "mod-browser/checks-1";
/// The game's mod folder and on-list, beside `options.txt` (`crate::ha_launcher::client::mod_list`).
pub const MODS_DIR: &str = "sunrise-mods";
const MODS_LIST: &str = "sunrise-mods.txt";
/// How deep required mods are followed.
const MAX_DEPTH: usize = 3;

/// The loaders whose jars port-pack reads.
pub const LOADERS: [&str; 4] = ["neoforge", "fabric", "forge", "quilt"];

/// How well a checked mod runs.
pub fn support_of(check: &Check) -> Support {
    match check.verdict {
        Verdict::Works => Support::Works,
        Verdict::Partly => Support::Partial(check.summary.clone()),
        Verdict::No => Support::No(check.summary.clone()),
    }
}

fn checks(home: &Path) -> PathBuf {
    home.join(CHECKS)
}

/// The folder a file's check is kept in, by its checksum.
fn checked_dir(home: &Path, file: &FileRef) -> Option<PathBuf> {
    let (_, hash) = file.checksum()?;
    let hash: String = hash
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(40)
        .collect();
    (hash.len() >= 32).then(|| checks(home).join(hash))
}

fn read_check(dir: &Path) -> Option<Check> {
    serde_json::from_str(&fs::read_to_string(dir.join("check.json")).ok()?).ok()
}

/// The check of `file` if it was made before.
pub fn cached(home: &Path, file: &FileRef) -> Option<Check> {
    read_check(&checked_dir(home, file)?)
}

/// Checks `file`: the cached answer, else its jar downloaded, carried over and read. The jar
/// itself isn't kept; the carry is, when something of it ports, for the install to copy.
pub fn check_file(
    home: &Path,
    source: &dyn Source,
    file: &FileRef,
    progress: &dyn Fn(f32),
) -> Result<Check, String> {
    let dir = checked_dir(home, file).ok_or("Its source gives no checksum.")?;
    if let Some(c) = read_check(&dir)
        && dir.join("original.jar").is_file()
    {
        return Ok(c);
    }
    let jar = source.fetch(file, &checks(home).join(".downloads"), progress)?;
    let part = dir.with_extension("part");
    let _ = fs::remove_dir_all(&part);
    let result = check::check(&jar, &part);
    let c = result.inspect_err(|_| {
        let _ = fs::remove_dir_all(&part);
        let _ = fs::remove_file(&jar);
    })?;
    if c.verdict == Verdict::No {
        for d in ["carry", "outside"] {
            let _ = fs::remove_dir_all(part.join(d));
        }
    }
    // Keep the checked source JAR for the Java runtime as well as the content-port cache.
    fs::rename(&jar, part.join("original.jar"))
        .map_err(|e| format!("could not preserve checked Java mod JAR: {e}"))?;
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&part, &dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(c)
}

/// The version of `project` to install and its check.
pub fn check_project(
    home: &Path,
    source: &dyn Source,
    project: &Project,
    everything: bool,
    progress: &dyn Fn(f32),
) -> Result<(Version, Check), String> {
    let versions = source.versions(project)?;
    let version = pick(Kind::Mod, &versions, everything)
        .cloned()
        .ok_or_else(|| match versions.iter().find_map(|v| v.blocked.clone()) {
            Some(why) => format!("{} can't be downloaded from here: {why}", project.title),
            None => format!(
                "{} has no Fabric, NeoForge or Forge version Sunrise can port.",
                project.title
            ),
        })?;
    let file = version.file().expect("pick keeps versions with a file");
    let check = check_file(home, source, file, progress)?;
    Ok((version, check))
}

/// Whether mod `id` is on in `sunrise-mods.txt`.
pub fn is_enabled(home: &Path, id: &str) -> bool {
    let key = format!("mod.{id}");
    fs::read_to_string(home.join(MODS_LIST))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(':'))
        .any(|(k, v)| k.trim() == key && v.trim() == "true")
}

/// Turns mod `id` on (or off) in `sunrise-mods.txt`, keeping the other lines.
pub fn set_enabled(home: &Path, id: &str, on: bool) -> Result<(), String> {
    let path = home.join(MODS_LIST);
    let text = fs::read_to_string(&path).unwrap_or_default();
    let key = format!("mod.{id}");
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| l.split_once(':').is_none_or(|(k, _)| k.trim() != key))
        .map(str::to_owned)
        .collect();
    if on {
        lines.push(format!("{key}:true"));
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_dir(&src, &dst)?;
        } else {
            fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        }
    }
    Ok(())
}


/** Installs the original Fabric JAR for the Java runtime, independently of the
 * Sunrise content port. The source JAR is copied into java-mods with a validated metadata
 * sidecar and extracted nested libraries, so the runtime can discover it deterministically.
 */
pub(crate) fn install_runtime_artifact_from_jar(jar: &Path, home: &Path) -> Result<Option<String>, String> {
    use sunrise_mod_package::fabric::Metadata;

    let metadata = match Metadata::from_jar(jar) {
        Ok(metadata) => metadata,
        Err(error) if error.contains("fabric.mod.json") => return Ok(None),
        Err(error) => return Err(error),
    };
    let directory = home.join("java-mods");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let id = &metadata.id;
    let target_jar = directory.join(format!("{id}.jar"));
    let target_sidecar = directory.join(format!("{id}.fabric.json"));
    let target_libraries = directory.join(format!("{id}.libraries"));

    let any_existing = target_jar.exists() || target_sidecar.exists() || target_libraries.exists();
    if any_existing {
        let existing = fs::read_to_string(&target_sidecar)
            .ok()
            .and_then(|raw| Metadata::parse(&raw).ok());
        if existing.as_ref().is_none_or(|old| old.id != *id) || !target_jar.is_file() {
            return Err(format!("java-mods/{id} already exists and is not a managed Fabric install"));
        }
    }

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let stage = directory.join(format!(".{id}.stage-{nonce}"));
    let backup = directory.join(format!(".{id}.backup-{nonce}"));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let staged_jar = stage.join(format!("{id}.jar"));
    let staged_sidecar = stage.join(format!("{id}.fabric.json"));
    let staged_libraries = stage.join(format!("{id}.libraries"));
    let prepared = (|| -> Result<(), String> {
        fs::copy(jar, &staged_jar).map_err(|e| e.to_string())?;
        let metadata_json = Metadata::read_json_from_jar(jar)?;
        fs::write(&staged_sidecar, metadata_json).map_err(|e| e.to_string())?;
        metadata.extract_nested_jars(jar, &staged_libraries)?;
        Ok(())
    })();
    if let Err(error) = prepared {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }

    let old_paths = [&target_jar, &target_sidecar, &target_libraries];
    let mut backed_up: Vec<(PathBuf, PathBuf)> = Vec::new();
    if any_existing {
        fs::create_dir(&backup).map_err(|e| e.to_string())?;
        for path in old_paths {
            if path.exists() {
                let destination = backup.join(path.file_name().unwrap());
                if let Err(error) = fs::rename(path, &destination) {
                    for (original, saved) in backed_up.iter().rev() {
                        let _ = fs::rename(saved, original);
                    }
                    let _ = fs::remove_dir_all(&backup);
                    let _ = fs::remove_dir_all(&stage);
                    return Err(format!("could not preserve previous Fabric artifact: {error}"));
                }
                backed_up.push((path.to_path_buf(), destination));
            }
        }
    }

    let staged_paths = [&staged_jar, &staged_sidecar, &staged_libraries];
    let final_paths = [&target_jar, &target_sidecar, &target_libraries];
    for (source, target) in staged_paths.into_iter().zip(final_paths) {
        if let Err(error) = fs::rename(source, target) {
            for installed in final_paths {
                if installed.exists() {
                    let _ = if installed.is_dir() { fs::remove_dir_all(installed) } else { fs::remove_file(installed) };
                }
            }
            for (original, saved) in backed_up.iter().rev() {
                let _ = fs::rename(saved, original);
            }
            let _ = fs::remove_dir_all(&backup);
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("could not commit Fabric artifact {}: {error}", target.display()));
        }
    }
    let _ = fs::remove_dir_all(&stage);
    let _ = fs::remove_dir_all(&backup);
    Ok(Some(id.clone()))
}

/// Removes only a Fabric runtime artifact whose sidecar still identifies the expected mod.
fn remove_runtime_artifact(home: &Path, id: &str) {
    use sunrise_mod_package::fabric::Metadata;
    let directory = home.join("java-mods");
    let sidecar = directory.join(format!("{id}.fabric.json"));
    let owned = fs::read_to_string(&sidecar)
        .ok()
        .and_then(|raw| Metadata::parse(&raw).ok())
        .is_some_and(|metadata| metadata.id == id);
    if !owned { return; }
    let _ = fs::remove_file(directory.join(format!("{id}.jar")));
    let _ = fs::remove_file(sidecar);
    let _ = fs::remove_dir_all(directory.join(format!("{id}.libraries")));
}

/// Installs the Java mod `project`: checked, carried over into `sunrise-mods/<id>/` and turned
/// on, with the mods it requires that port too. A required mod with nothing to port (a library)
/// is listed in what was skipped. Returns the entries installed, the asked-for one last.
pub fn install(
    source: &dyn Source,
    project: &Project,
    everything: bool,
    home: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<Vec<Entry>, String> {
    let job = Job {
        source,
        everything,
        home,
        progress,
    };
    let mut done = Vec::new();
    job.add(project, false, 0, &mut done)?;
    Ok(done)
}

/// One install: where from, where to, and how it reports.
struct Job<'a> {
    source: &'a dyn Source,
    everything: bool,
    home: &'a Path,
    progress: &'a dyn Fn(&str, f32),
}

impl Job<'_> {
    fn add(
        &self,
        project: &Project,
        dependency: bool,
        depth: usize,
        done: &mut Vec<Entry>,
    ) -> Result<(), String> {
        let Job {
            source,
            everything,
            home,
            progress,
        } = *self;
        if done.iter().any(|e| e.project == project.id) {
            return Ok(());
        }
        let (version, check) = check_project(home, source, project, everything, &|f| {
            progress(&format!("Checking {}", project.title), f)
        })?;
        if check.verdict == Verdict::No {
            return Err(format!(
                "{} doesn't run in Sunrise: {}",
                project.title, check.summary
            ));
        }
        let mut skipped = check.skipped.clone();
        for id in &version.required {
            let Ok(needed) = source.project(id) else {
                continue;
            };
            if needed.kind != Kind::Mod || depth >= MAX_DEPTH {
                continue;
            }
            match self.add(&needed, true, depth + 1, done) {
                Ok(()) => {}
                Err(_) if dependency => {}
                Err(why) => skipped.push(format!("needs {}: {why}", needed.title)),
            }
        }
        let file = version.file().expect("pick keeps versions with a file");
        let carry = checked_dir(home, file)
            .expect("checked above")
            .join("carry");
        let relative = format!("{MODS_DIR}/{}", check.mod_id);
        let mut installed = super::installed::Installed::load(home);
        let ours = |e: &Entry| e.source == project.source && e.project == project.id;
        if let Some(other) = installed.entries.iter().find(|e| {
            e.kind == Kind::Mod
                && !ours(e)
                && (e.file == relative || e.namespaces.iter().any(|n| check.namespaces.contains(n)))
        }) {
            return Err(format!(
                "{} shares its id or namespace with {}, installed already: remove one first.",
                project.title, other.title
            ));
        }
        let target = home.join(&relative);
        let old = installed.entries.iter().find(|e| ours(e)).cloned();
        if target.exists() && old.as_ref().is_none_or(|o| o.file != relative) {
            return Err(format!(
                "{relative} is already there and wasn't installed by the browser: move it away first."
            ));
        }
        let checked_source_jar = checked_dir(home, file)
            .expect("checked above")
            .join("original.jar");
        let runtime_id = if project.loaders.iter().any(|loader| loader == "fabric") {
            match install_runtime_artifact_from_jar(&checked_source_jar, home) {
                Ok(id) => id,
                Err(error) => {
                    skipped.push(format!("Fabric runtime install: {error}"));
                    None
                }
            }
        } else {
            None
        };
        progress(&format!("Installing {}", project.title), 1.);
        let part = home.join(MODS_DIR).join(format!(".{}.part", check.mod_id));
        let _ = fs::remove_dir_all(&part);
        copy_dir(&carry, &part).inspect_err(|_| {
            let _ = fs::remove_dir_all(&part);
        })?;
        replace_directory(&part, &target)?;
        if let Some(old) = &old
            && old.file != relative
        {
            let old_path = home.join(&old.file);
            if old_path.is_dir() {
                let _ = fs::remove_dir_all(old_path);
            } else {
                let _ = fs::remove_file(old_path);
            }
            let _ = set_enabled(home, old.file.trim_start_matches("sunrise-mods/"), false);
        }
        set_enabled(home, &check.mod_id, true)?;
        let (algo, hash) = file.checksum().expect("checked files have one");
        let mut entry = Entry {
            source: project.source,
            project: project.id.clone(),
            slug: project.slug.clone(),
            title: project.title.clone(),
            kind: Kind::Mod,
            version: version.id.clone(),
            number: version.number.clone(),
            file: relative,
            checksum: format!("{algo}:{hash}"),
            page: project.page.clone(),
            dependency: dependency && old.as_ref().is_none_or(|o| o.dependency),
            verdict: Some(check.verdict.label().to_owned()),
            skipped,
            namespaces: check.namespaces.clone(),
        };
        if let Some(id) = runtime_id {
            entry.skipped.push(format!("Fabric bytecode saved for runtime as java-mods/{id}.jar; Loader execution is still experimental."));
        }
        installed.entries.retain(|e| !ours(e));
        installed.entries.push(entry.clone());
        installed.save(home)?;
        done.push(entry);
        Ok(())
    }
}

/// Commit a staged mod directory without deleting the working copy first.
/// If the final rename fails, restore the previous directory.
fn replace_directory(staged: &Path, target: &Path) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("{} has no parent folder.", target.display()))?;
    let name = target
        .file_name()
        .ok_or_else(|| format!("{} has no file name.", target.display()))?
        .to_string_lossy();
    let mut backup = parent.join(format!(".{name}.backup"));
    let mut suffix = 2u32;
    while backup.exists() {
        backup = parent.join(format!(".{name}.backup-{suffix}"));
        suffix = suffix.saturating_add(1);
    }

    let had_previous = target.exists();
    if had_previous {
        fs::rename(target, &backup)
            .map_err(|e| format!("could not preserve the current mod {}: {e}", target.display()))?;
    }
    if let Err(error) = fs::rename(staged, target) {
        if had_previous {
            if let Err(restore) = fs::rename(&backup, target) {
                return Err(format!(
                    "could not install {}: {error}; restoring the previous mod also failed: {restore}. Previous files remain at {}",
                    target.display(),
                    backup.display()
                ));
            }
        }
        return Err(format!("could not install {}: {error}", target.display()));
    }
    if had_previous {
        fs::remove_dir_all(&backup)
            .map_err(|e| format!("installed {}, but could not remove backup {}: {e}", target.display(), backup.display()))?;
    }
    Ok(())
}

/// Removes an installed mod's folder and turns it off.
pub fn remove(home: &Path, entry: &Entry) -> Result<(), String> {
    let Some(id) = entry.file.strip_prefix("sunrise-mods/") else {
        return Err(format!("{} isn't in {MODS_DIR}/.", entry.file));
    };
    let id = id.strip_suffix(".jar").unwrap_or(id);
    let path = home.join(&entry.file);
    let fallback_runtime_id = if path.is_file() {
        sunrise_mod_package::fabric::Metadata::from_jar(&path).ok().map(|metadata| metadata.id)
    } else {
        None
    };
    let removed = if path.is_dir() {
        fs::remove_dir_all(&path)
    } else {
        fs::remove_file(&path)
    };
    match removed {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", entry.file)),
    }
    set_enabled(home, id, false)?;
    remove_runtime_artifact(home, id);
    if let Some(runtime_id) = fallback_runtime_id {
        if runtime_id != id {
            remove_runtime_artifact(home, &runtime_id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fabric_runtime_install_saves_metadata_and_nested_jars_for_discovery() {
        use std::io::Write;
        let home = std::env::temp_dir().join(format!("sunrise-fabric-runtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let source = home.join("source.jar");
        let metadata = r#"{"schemaVersion":1,"id":"runtime_example","version":"1.0.0","jars":[{"file":"META-INF/jars/library.jar"}]}"#;
        let mut archive = zip::ZipWriter::new(fs::File::create(&source).unwrap());
        archive.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(metadata.as_bytes()).unwrap();
        archive.start_file("META-INF/jars/library.jar", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(b"nested library").unwrap();
        archive.finish().unwrap();

        assert_eq!(install_runtime_artifact_from_jar(&source, &home).unwrap().as_deref(), Some("runtime_example"));
        let found = sunrise_mod_package::java_classpath::discover_mod_artifacts(&home).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "runtime_example");
        assert_eq!(found[0].nested_jars.len(), 1);
        assert!(home.join("java-mods/runtime_example.libraries/META-INF/jars/library.jar").is_file());

        remove_runtime_artifact(&home, "runtime_example");
        assert!(sunrise_mod_package::java_classpath::discover_mod_artifacts(&home).unwrap().is_empty());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn replacing_a_mod_keeps_the_previous_copy_until_the_new_one_is_committed() {
        let home = std::env::temp_dir().join(format!("sunrise-java-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let mods = home.join(MODS_DIR);
        let target = mods.join("example");
        let staged = mods.join(".example.part");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&staged).unwrap();
        fs::write(target.join("old.txt"), b"old").unwrap();
        fs::write(staged.join("new.txt"), b"new").unwrap();

        replace_directory(&staged, &target).unwrap();

        assert!(!target.join("old.txt").exists());
        assert_eq!(fs::read(target.join("new.txt")).unwrap(), b"new");
        assert!(!staged.exists());
        assert!(!mods.join(".example.backup").exists());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_on_list_keeps_other_lines() {
        let home = std::env::temp_dir().join(format!("sunrise-java-mods-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join(MODS_LIST),
            "mod.coords_hud:true\nmod.ruby:false\n",
        )
        .unwrap();
        set_enabled(&home, "ruby", true).unwrap();
        set_enabled(&home, "gem", true).unwrap();
        assert_eq!(
            fs::read_to_string(home.join(MODS_LIST)).unwrap(),
            "mod.coords_hud:true\nmod.ruby:true\nmod.gem:true\n"
        );
        set_enabled(&home, "ruby", false).unwrap();
        set_enabled(&home, "gem", false).unwrap();
        assert_eq!(
            fs::read_to_string(home.join(MODS_LIST)).unwrap(),
            "mod.coords_hud:true\n"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn checks_are_kept_by_checksum() {
        let home = Path::new("/h");
        let file = |sha512: Option<&str>, sha1: Option<&str>| FileRef {
            url: String::new(),
            name: "a.jar".into(),
            size: 1,
            sha512: sha512.map(str::to_owned),
            sha256: None,
            sha1: sha1.map(str::to_owned),
            primary: true,
        };
        let long = "ab".repeat(64);
        assert_eq!(
            checked_dir(home, &file(Some(&long), None)).unwrap(),
            home.join(CHECKS).join("ab".repeat(20))
        );
        assert!(checked_dir(home, &file(None, Some("../../etc"))).is_none());
        assert!(checked_dir(home, &file(None, None)).is_none());
    }
}
