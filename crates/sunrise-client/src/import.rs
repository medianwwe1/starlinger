//! Files handed to the game from outside its folder (Android's "Open with", share and file
//! picker): what each one is, and putting it where the game finds it.
//!
//! The activity copies a file into the inbox (`inbox_dir`) as `<name>.part` and renames it to
//! `<name>` once complete. `Inbox` installs one complete file at a time on a worker thread and
//! removes it from the inbox, whatever the outcome.
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

/// Where files to import arrive.
pub fn inbox_dir() -> PathBuf {
    crate::logging::private_home().join("import-inbox")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ResourcePack,
    /// A pack with `data/` and no `assets/`: for `datapacks/`, chosen when a world is created.
    DataPack,
    ShaderPack,
    World,
    Mod,
    /// A Modrinth Java modpack imported into its own isolated profile.
    Modpack,
    /// A native mod (`sunrise-native.json`): for `sunrise-native-mods/`, compiled from there.
    NativeMod,
    /// A custom GPU driver package (`meta.json`): for `gpu-drivers/`, loaded at the next
    /// start (`gpu_drivers`).
    GpuDriver,
    /// A folder sunrise-prepare made (`sunrise-resources.json`), zipped.
    Resources,
    /// Bedrock Edition content (.mcpack, .mcaddon, .mcworld, .mctemplate).
    Bedrock,
    /// A PNG: a player skin for `skins/` (`own_skin`).
    Skin,
    Unknown,
}

/// What a file is, and the folder inside the archive its content starts at: "" for the root, or
/// "name/" for its only top folder (an archive made by zipping the folder itself).
pub fn classify(path: &Path) -> (Kind, String) {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        "mcpack" | "mcaddon" | "mcworld" | "mctemplate"
    ) {
        return (Kind::Bedrock, String::new());
    }
    // A picked image may have lost its extension on the way: its first bytes tell.
    let mut head = [0u8; 8];
    if File::open(path).is_ok_and(|mut f| io::Read::read_exact(&mut f, &mut head).is_ok())
        && crate::own_skin::is_png(&head)
    {
        return (Kind::Skin, String::new());
    }
    let Some(names) = File::open(path)
        .ok()
        .and_then(|f| zip::ZipArchive::new(f).ok())
        .map(|a| {
            a.file_names()
                .filter_map(|n| n.ok().map(|n| n.into_owned()))
                .collect::<Vec<_>>()
        })
    else {
        return (Kind::Unknown, String::new());
    };
    // Modrinth packs are profiles, not ordinary ZIP/resource-pack imports.
    if ext == "mrpack" && names.iter().any(|n| n == sunrise_mod_package::mrpack::MANIFEST) {
        return (Kind::Modpack, String::new());
    }
    // Fabric jars are converted into native Sunrise content packages on Android.
    // This is intentionally limited to Fabric metadata, not arbitrary ZIPs named .jar.
    #[cfg(target_os = "android")]
    if ext == "jar" && names.iter().any(|n| n == "fabric.mod.json") {
        return (Kind::Mod, String::new());
    }
    // A custom GPU driver (Turnip, PanVK, RADV...): `meta.json` names the driver library.
    if let Some(prefix) = crate::gpu_drivers::manifest_prefix(&names)
        && crate::gpu_drivers::read_manifest(path, &prefix).is_some()
    {
        return (Kind::GpuDriver, prefix);
    }
    let found = |marker: &str| marker_prefix(&names, marker);
    // Starling: and Starling 0.8.0's (Horizon's preparer named it `horizon-resources.json`), which a
    // player with a slow connection kept to import instead of downloading the game's files (#1065).
    if let Some(prefix) = found("sunrise-resources.json").or_else(|| found(HORIZON_RESOURCES)) {
        return (Kind::Resources, prefix);
    }
    if names.iter().any(|n| n == "sunrise-native.json") {
        return (Kind::NativeMod, String::new());
    }
    // A flat package with native code (Sunrise's native mod) goes where Compile reads it.
    if (ext == "smod" || names.iter().any(|n| n == "sunrise-mod.toml"))
        && sunrise_mod_package::index::native::holds(path)
    {
        return (Kind::NativeMod, String::new());
    }
    if let Some(prefix) = found("sunrise-mod.toml") {
        return (Kind::Mod, prefix);
    }
    // Median’s Edge branded package extension. The on-disk package format remains the
    // existing Sunrise mod archive; the extension is only an import alias, not a bytecode
    // conversion or a claim that arbitrary Java jars are native mods.
    if ext == "smod" || ext == "medimod" {
        return (Kind::Mod, String::new());
    }
    if let Some(prefix) = found("level.dat") {
        return (Kind::World, prefix);
    }
    if let Some(prefix) = found("pack.mcmeta") {
        let holds = |top: &str| {
            let at = format!("{prefix}{top}/");
            names.iter().any(|n| n.starts_with(&at))
        };
        let kind = if holds("data") && !holds("assets") {
            Kind::DataPack
        } else {
            Kind::ResourcePack
        };
        return (kind, prefix);
    }
    // OptiFine and Iris packs: a `shaders/` folder.
    if let Some(prefix) = names.iter().find_map(|n| match n.split_once('/') {
        Some(("shaders", _)) => Some(String::new()),
        Some((top, rest)) if rest.starts_with("shaders/") => Some(format!("{top}/")),
        _ => None,
    }) {
        return (Kind::ShaderPack, prefix);
    }
    (Kind::Unknown, String::new())
}

/// The next complete file of the inbox as a custom button's picture, taken out of it: any size,
/// and no skin. None while none has arrived.
pub fn take_picture() -> Option<Result<(u32, u32, Vec<u8>), String>> {
    picture_in(&inbox_dir())
}

fn picture_in(dir: &Path) -> Option<Result<(u32, u32, Vec<u8>), String>> {
    let entry = fs::read_dir(dir).ok()?.flatten().find(|e| {
        !e.file_name().to_string_lossy().ends_with(".part")
            && e.file_type().is_ok_and(|t| t.is_file())
    })?;
    let name = entry.file_name().to_string_lossy().into_owned();
    let decoded = fs::read(entry.path())
        .map_err(|e| format!("could not read {name}: {e}"))
        .and_then(|bytes| {
            crate::hud::decode_bytes(&bytes).map_err(|_| format!("{name} is not a PNG"))
        });
    let _ = fs::remove_file(entry.path());
    Some(decoded)
}

/// `marker` at the archive's root (""), or one folder down ("folder/").
fn marker_prefix(names: &[String], marker: &str) -> Option<String> {
    if names.iter().any(|n| n == marker) {
        return Some(String::new());
    }
    names.iter().find_map(|n| {
        let (top, rest) = n.split_once('/')?;
        (rest == marker).then(|| format!("{top}/"))
    })
}

/// Where imports go: the game folder, and the prepared resources' folder.
#[derive(Clone, Debug)]
pub struct Places {
    pub game: PathBuf,
    pub resources: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub kind: Kind,
    /// What the player reads: what was added, and where to turn it on.
    pub message: String,
    /// The file made, for what the game puts to use at once (a skin is chosen).
    pub path: Option<PathBuf>,
}

/// Put the file `name` (at `path`) where the game finds it.
pub fn install(path: &Path, name: &str, places: &Places) -> Result<Installed, String> {
    // Starling: a Horizon package (`.hmod`) is a copy of it rewritten as Sunrise's, as the
    // catalog's install adopts it, and then imported as one.
    if sunrise_mod_package::horizon::holds(path) {
        let adopted = path.with_extension("adopted.smod");
        let result = fs::copy(path, &adopted)
            .map_err(|e| format!("could not import {name}: {e}"))
            .and_then(|_| {
                sunrise_mod_package::horizon::adopt(&adopted)
                    .map_err(|e| format!("could not import {name}: {e}"))
            })
            .and_then(|()| {
                let stem = Path::new(name)
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                install(&adopted, &format!("{stem}.smod"), places)
            });
        let _ = fs::remove_file(&adopted);
        return result;
    }
    let (kind, prefix) = classify(path);
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_owned());
    // An archive of one folder is named after the folder.
    let title = if prefix.is_empty() {
        safe_name(&stem)
    } else {
        safe_name(prefix.trim_end_matches('/'))
    };
    let fail = |e: io::Error| format!("could not import {name}: {e}");
    let mut made = None;
    let message = match kind {
        Kind::Modpack => {
            #[cfg(target_os = "android")]
            {
                return install_mrpack(path, name, places);
            }
            #[cfg(not(target_os = "android"))]
            {
                return Err("Modrinth pack profile import is available in the Android launcher".into());
            }
        }
        Kind::ResourcePack | Kind::DataPack | Kind::ShaderPack => {
            let (folder, what) = match kind {
                Kind::ResourcePack => ("resourcepacks", "Resource pack"),
                Kind::DataPack => ("datapacks", "Data pack"),
                _ => ("shaderpacks", "Shader pack"),
            };
            let dir = places.game.join(folder);
            fs::create_dir_all(&dir).map_err(fail)?;
            if prefix.is_empty() {
                // Packs are read from their zip.
                let to = unique(&dir, &title, ".zip");
                copy_file(path, &to).map_err(fail)?;
            } else {
                extract_into(path, &prefix, &unique(&dir, &title, ""), &[]).map_err(fail)?;
            }
            let turn_on = match kind {
                Kind::ResourcePack => "turn it on in Options > Resource Packs",
                Kind::DataPack => "pick it in Create New World > More > Data Packs",
                _ => "pick it in Video Settings > Shader Pack",
            };
            format!("{what} \"{title}\" added: {turn_on}")
        }
        Kind::World => {
            let dir = places.game.join("saves");
            fs::create_dir_all(&dir).map_err(fail)?;
            extract_into(path, &prefix, &unique(&dir, &title, ""), &["session.lock"])
                .map_err(fail)?;
            format!("World \"{title}\" added to Singleplayer")
        }
        Kind::Mod => {
            if path.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("jar")) {
                #[cfg(target_os = "android")]
                {
                    return install_fabric_jar(path, name, places);
                }
                #[cfg(not(target_os = "android"))]
                {
                    return Err("Fabric JAR conversion is available in the Android launcher".into());
                }
            }
            let dir = places.game.join("sunrise-mods");
            fs::create_dir_all(&dir).map_err(fail)?;
            if prefix.is_empty() {
                copy_file(path, &unique(&dir, &title, ".smod")).map_err(fail)?;
            } else {
                extract_into(path, &prefix, &unique(&dir, &title, ""), &[]).map_err(fail)?;
            }
            format!(
                "Mod \"{title}\" added: turn it on in Options > Mods, or, if it adds blocks or items, pick it for a new world in Create New World > More > Mods & Data Packs"
            )
        }
        Kind::NativeMod => {
            // Either format: the registry's `sunrise-native.json` bundle or a flat package.
            let bundle = sunrise_mod_package::index::native::Bundle::read(path)
                .map_err(|e| format!("{name} can't be added: {e}"))?;
            let id = bundle.manifest.id.clone();
            let dir = places.game.join("sunrise-native-mods");
            fs::create_dir_all(&dir).map_err(fail)?;
            copy_file(path, &dir.join(format!("{id}.hnmod"))).map_err(fail)?;
            format!("Native mod \"{id}\" added: compile it in Options > Mods")
        }
        Kind::GpuDriver => {
            let driver = crate::gpu_drivers::install_from_zip(path, &title)
                .map_err(|e| format!("{name} can't be added: {e}"))?;
            format!(
                "GPU driver \"{}\" added: pick it in Video Settings > GPU Drivers",
                driver.meta.name
            )
        }
        Kind::Resources => resources_message(install_resources(path, &prefix, &places.resources)?),
        Kind::Skin => {
            // The file as it came: the game lays out a legacy 64x32 one when it reads it.
            let bytes = fs::read(path).map_err(fail)?;
            crate::own_skin::decode(&bytes).map_err(|e| format!("{name} is not a skin: {e}"))?;
            let dir = places.game.join(crate::own_skin::DIR);
            fs::create_dir_all(&dir).map_err(fail)?;
            let to = unique(&dir, &title, ".png");
            copy_file(path, &to).map_err(fail)?;
            made = Some(to);
            format!("Skin \"{title}\" added and put on")
        }
        Kind::Bedrock => {
            return Err(format!(
                "{name} is Bedrock Edition content: this game plays Java Edition packs, worlds and mods"
            ));
        }
        Kind::Unknown => {
            return Err(format!(
                "the game does not know what {name} is: it takes resource packs, shader packs, \
                 worlds, mods and GPU drivers as .zip or .starling, and skins as .png"
            ));
        }
    };
    Ok(Installed {
        kind,
        message,
        path: made,
    })
}

/// Unpack prepared resources beside the current ones, check they are for this Sunrise, then
/// swap them in: a failed import leaves the old ones as they were.
/// Starling 0.8.0's prepared resources' manifest: Horizon's preparer named it so.
const HORIZON_RESOURCES: &str = "horizon-resources.json";

/// What the player reads once [`install_resources`] took a zip: `older` when an older preparer made them.
fn resources_message(older: bool) -> String {
    if older {
        "Minecraft resources from an older Starling imported: the game prepares them again at its \
         next start, taking their sounds and languages instead of downloading them"
            .to_owned()
    } else {
        "Minecraft resources imported".to_owned()
    }
}

/// Starling: a zip of prepared resources picked in the launcher (`ha_launcher::documents`), whose
/// `pack.mcmeta` made it a resource pack there (#1065): installed as the game's own resources at
/// `resources`. `None` when it holds no resources' manifest.
pub fn install_resources_zip(path: &Path, resources: &Path) -> Option<Result<String, String>> {
    let (kind, prefix) = classify(path);
    (kind == Kind::Resources)
        .then(|| install_resources(path, &prefix, resources).map(resources_message))
}

/// Whether the resources came from an older preparer (Starling 0.8.0's `horizon-resources.json`): their
/// manifest takes Sunrise's name, and the next start, finding no stamp of this preparer, sets them
/// aside and prepares again taking their assets (`preparer::set_aside_stale`).
fn install_resources(path: &Path, prefix: &str, resources: &Path) -> Result<bool, String> {
    let staged = sibling(resources, ".new");
    let _ = fs::remove_dir_all(&staged);
    extract_into(path, prefix, &staged, &[])
        .map_err(|e| format!("could not unpack the resources: {e}"))?;
    let older = !staged.join("sunrise-resources.json").is_file()
        && staged.join(HORIZON_RESOURCES).is_file();
    if older
        && let Err(e) = fs::rename(
            staged.join(HORIZON_RESOURCES),
            staged.join("sunrise-resources.json"),
        )
    {
        let _ = fs::remove_dir_all(&staged);
        return Err(format!("could not take the resources: {e}"));
    }
    let manifest: serde_json::Value = fs::read(staged.join("sunrise-resources.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let wanted = i64::from(sunrise_world::DATA_VERSION);
    if manifest["data_version"].as_i64() != Some(wanted) {
        let _ = fs::remove_dir_all(&staged);
        return Err(format!(
            "these resources are for another Minecraft version (data version {}, Sunrise needs {wanted})",
            manifest["data_version"]
        ));
    }
    let old = sibling(resources, ".old");
    let _ = fs::remove_dir_all(&old);
    if resources.exists() {
        fs::rename(resources, &old).map_err(|e| format!("could not replace the resources: {e}"))?;
    }
    if let Err(e) = fs::rename(&staged, resources) {
        // Put the old ones back.
        let _ = fs::rename(&old, resources);
        return Err(format!("could not replace the resources: {e}"));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(older)
}

/// `dir/name.suffix` beside `path`'s folder name: `resources` -> `resources.new`.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// A file or folder name made of `name` that has no path separators or reserved characters.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() {
        "Imported".to_owned()
    } else {
        cleaned
    }
}

/// `dir/name<ext>`, or `dir/name (2)<ext>` and so on when that is taken.
fn unique(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{name}{ext}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{name} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("an unused name")
}

/// Copy through a `.part` file, so a failed copy leaves nothing the game would read.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let part = sibling(to, ".part");
    fs::copy(from, &part)?;
    fs::rename(&part, to)
}

/// Convert a Fabric jar's portable assets/data into a native content package.

/// One installed Modrinth Java-mod profile. The selected profile is loaded by the embedded
/// Fabric runtime on the next game launch; its configs and overrides stay isolated here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModpackProfile {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub minecraft_version: String,
    pub dependencies: std::collections::BTreeMap<String, String>,
    pub mod_count: usize,
    pub directory: PathBuf,
}

/// Lists valid installed Modrinth profiles under <game_dir>/java-modpacks.
pub fn list_modpack_profiles(game_dir: &Path) -> io::Result<Vec<ModpackProfile>> {
    let root = game_dir.join("java-modpacks");
    match fs::symlink_metadata(&root) {
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "modpack profile root is not a real directory"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    }
    let entries = fs::read_dir(&root)?;
    let mut profiles = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let manifest_path = path.join("modrinth.index.json");
        let text = match fs::read_to_string(&manifest_path) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let manifest = match sunrise_mod_package::mrpack::Manifest::parse(&text) {
            Ok(manifest) => manifest,
            Err(_) => continue,
        };
        profiles.push(ModpackProfile {
            id: entry.file_name().to_string_lossy().into_owned(),
            name: manifest.name,
            summary: manifest.summary,
            minecraft_version: manifest.dependencies.get("minecraft").cloned().unwrap_or_default(),
            dependencies: manifest.dependencies.clone(),
            mod_count: manifest.files.len(),
            directory: path,
        });
    }
    profiles.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    Ok(profiles)
}

/// Removes only a validated, real profile directory under <game_dir>/java-modpacks.
pub fn remove_modpack_profile(game_dir: &Path, id: &str) -> io::Result<()> {
    if id.is_empty() || id.len() > 96
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid modpack profile id"));
    }
    let root = game_dir.join("java-modpacks");
    let root_metadata = fs::symlink_metadata(&root)?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "modpack profile root is not a real directory"));
    }
    let target = root.join(id);
    let metadata = fs::symlink_metadata(&target)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "profile path is not a real directory"));
    }
    if fs::read_to_string(game_dir.join("active-java-modpack.txt"))
        .is_ok_and(|active| active.trim() == id)
    {
        fs::remove_file(game_dir.join("active-java-modpack.txt"))?;
    }
    fs::remove_dir_all(target)
}

/// Downloads a Modrinth pack into a separate Java-mod profile. The original manifest and all
/// verified JARs stay intact; the imported profile becomes active after its staged install commits.
#[cfg(target_os = "android")]
fn download_modpack_file(url: &str, filename: &str, expected_size: u64, sha512_expected: Option<&str>, sha1_expected: Option<&str>, folder: &Path) -> Result<(), String> {
    use sha2::Digest;
    use std::io::{Read, Write};
    if !url.starts_with("https://") || url.len() > 4096 || url.chars().any(char::is_whitespace) { return Err("invalid HTTPS URL".into()); }
    if sha512_expected.is_none() && sha1_expected.is_none() { return Err("missing file checksum".into()); }
    if expected_size > (1u64 << 30) { return Err("file exceeds 1 GiB limit".into()); }
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let target = folder.join(filename);
    let part = folder.join(format!(".{filename}.part"));
    let result = (|| {
        let response = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(20)).timeout_read(std::time::Duration::from_secs(90)).build().get(url).call().map_err(|e| format!("download failed: {e}"))?;
        let mut reader = response.into_reader();
        let mut output = fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut h512 = sha2::Sha512::new();
        let mut h1 = sha1::Sha1::new();
        let mut total = 0u64;
        let mut buffer = [0u8; 65536];
        loop {
            let n = reader.read(&mut buffer).map_err(|e| format!("download interrupted: {e}"))?;
            if n == 0 { break; }
            total = total.checked_add(n as u64).ok_or("file size overflow")?;
            if total > expected_size || total > (1u64 << 30) { return Err("download exceeds declared size".into()); }
            h512.update(&buffer[..n]); h1.update(&buffer[..n]);
            output.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        }
        if total != expected_size { return Err(format!("size mismatch: expected {expected_size}, got {total}")); }
        let hex = |b: &[u8]| b.iter().map(|v| format!("{v:02x}")).collect::<String>();
        if let Some(want) = sha512_expected { if !hex(&h512.finalize()).eq_ignore_ascii_case(want) { return Err("SHA-512 mismatch".into()); } }
        else if let Some(want) = sha1_expected { if !hex(&h1.finalize()).eq_ignore_ascii_case(want) { return Err("SHA-1 mismatch".into()); } }
        output.sync_all().map_err(|e| e.to_string())?; drop(output);
        fs::rename(&part, &target).map_err(|e| e.to_string())?; Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&part); }
    result
}

#[cfg(target_os = "android")]
fn install_mrpack(path: &Path, name: &str, places: &Places) -> Result<Installed, String> {
    use sunrise_mod_package::mrpack::Modpack;

    let pack = Modpack::read(path).map_err(|e| format!("{name} is not a valid Modrinth pack: {e}"))?;
    let root = places.game.join("java-modpacks");
    fs::create_dir_all(&root).map_err(|e| format!("could not prepare modpack profiles: {e}"))?;
    let profile_id = safe_name(&pack.manifest.version_id);
    let target = root.join(&profile_id);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(format!("{} already exists and is not a profile folder", target.display()));
        }
        let existing_manifest = fs::read_to_string(target.join("modrinth.index.json"))
            .map_err(|e| format!("{} already exists but has no readable Modrinth manifest: {e}", target.display()))?;
        let existing = sunrise_mod_package::mrpack::Manifest::parse(&existing_manifest)
            .map_err(|e| format!("{} already exists but its manifest is invalid: {e}", target.display()))?;
        if existing.version_id != pack.manifest.version_id {
            return Err(format!(
                "profile ID collision: {} belongs to Modrinth version {}, not {}",
                target.display(), existing.version_id, pack.manifest.version_id
            ));
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let staging = root.join(format!(".{profile_id}.importing-{}-{nonce}", std::process::id()));
    let backup = root.join(format!(".{profile_id}.backup-{}-{nonce}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir(&staging).map_err(|e| format!("could not stage modpack profile: {e}"))?;

    let result = (|| {
        for (index, file) in pack.manifest.files.iter().enumerate() {
            if file.env.as_ref().and_then(|env| env.client.as_deref()) == Some("unsupported") {
                continue;
            }
            let relative = Path::new(&file.path);
            let filename = relative.file_name()
                .ok_or_else(|| format!("{} has no file name", file.path))?;
            let parent = relative.parent().unwrap_or_else(|| Path::new(""));
            let folder = staging.join(parent);
            fs::create_dir_all(&folder)
                .map_err(|e| format!("could not prepare {}: {e}", file.path))?;
            let filename = filename.to_string_lossy().into_owned();
            let mut last_error = None;
            let mut downloaded = false;
            for url in &file.downloads {
                match download_modpack_file(url, &filename, file.file_size, file.hashes.sha512.as_deref(), file.hashes.sha1.as_deref(), &folder) {
                    Ok(()) => { downloaded = true; break; }
                    Err(error) => last_error = Some(error),
                }
            }
            if !downloaded {
                return Err(format!(
                    "Could not download {} (file {}): {}",
                    file.path,
                    index + 1,
                    last_error.unwrap_or_else(|| "no usable download URL".into())
                ));
            }
        }
        Modpack::extract_overrides(path, &staging)
            .map_err(|e| format!("could not install modpack overrides: {e}"))?;
        let manifest = serde_json::to_vec_pretty(&pack.manifest)
            .map_err(|e| format!("could not save modpack manifest: {e}"))?;
        fs::write(staging.join("modrinth.index.json"), manifest)
            .map_err(|e| format!("could not save modpack manifest: {e}"))?;
        let game_version = pack.manifest.dependencies.get("minecraft")
            .map(String::as_str).unwrap_or("unspecified");
        let requirements = pack.manifest.dependencies.iter()
            .map(|(name, version)| format!("{name}={version}"))
            .collect::<Vec<_>>()
            .join(", ");
        fs::write(
            staging.join("profile-status.txt"),
            format!(
                "Imported from Modrinth. Required dependencies: {requirements}. Minecraft: {game_version}. This profile is selected for the next launch through Median's Edge's embedded Fabric runtime.\n"
            ),
        ).map_err(|e| format!("could not write profile status: {e}"))?;
        Ok(())
    })();

    if let Err(error) = result {
        // If override rollback could not restore a replaced file, keep its recovery directory.
        if !error.contains("recovery files kept at") {
            let _ = fs::remove_dir_all(&staging);
        }
        return Err(format!("could not import {name}: {error}"));
    }
    let had_profile = match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            fs::rename(&target, &backup)
                .map_err(|e| format!("could not back up the previous profile: {e}"))?;
            true
        }
        Ok(_) => return Err(format!("{} is not a replaceable profile folder", target.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("{}: {error}", target.display())),
    };
    if let Err(error) = fs::rename(&staging, &target) {
        if had_profile {
            if let Err(restore) = fs::rename(&backup, &target) {
                return Err(format!(
                    "could not activate the new profile: {error}; previous profile is preserved at {} ({restore})",
                    backup.display()
                ));
            }
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("could not activate the new profile: {error}"));
    }
    if had_profile {
        let _ = fs::remove_dir_all(&backup);
    }
    let active_marker = places.game.join("active-java-modpack.txt");
    let marker_part = places.game.join(".active-java-modpack.part");
    fs::write(&marker_part, format!("{profile_id}\n"))
        .map_err(|e| format!("modpack was imported but its active selection could not be written: {e}"))?;
    fs::rename(&marker_part, &active_marker)
        .map_err(|e| format!("modpack was imported but its active selection could not be committed: {e}"))?;
    Ok(Installed {
        kind: Kind::Modpack,
        message: format!(
            "Modrinth pack \"{}\" imported into java-modpacks/{profile_id} and selected for the next launch. All mod downloads were checksum-verified; its mods, configs, and overrides remain isolated.",
            pack.manifest.name
        ),
        path: Some(target),
    })
}

#[cfg(target_os = "android")]
fn install_fabric_jar(path: &Path, name: &str, places: &Places) -> Result<Installed, String> {
    let raw_metadata = sunrise_mod_package::fabric::Metadata::read_json_from_jar(path)
        .map_err(|e| format!("{name} is not a valid Fabric mod: {e}"))?;
    let metadata = sunrise_mod_package::fabric::Metadata::parse(&raw_metadata)
        .map_err(|e| format!("{name} has invalid Fabric metadata: {e}"))?;
    let identity = sunrise_port_pack::jar::read_identity(path)
        .map_err(|e| format!("{name} is not a valid Fabric mod: {e}"))?;
    if identity.loader != sunrise_port_pack::jar::JarLoader::Fabric || identity.id != metadata.id {
        return Err(format!("{name} has inconsistent Fabric mod identity"));
    }
    let mixin_configs = sunrise_mod_package::fabric_transform::read_mixin_configs(path, &metadata.mixins)
        .map_err(|e| format!("{name} has invalid Mixin configuration: {e}"))?;
    let access_widener = metadata.access_widener.as_deref()
        .map(|aw_path| sunrise_mod_package::fabric_transform::read_access_widener(path, aw_path))
        .transpose()
        .map_err(|e| format!("{name} has invalid access widener: {e}"))?;

    // Keep the original bytecode intact. The conversion pipeline only carries selected
    // data/assets and cannot execute arbitrary Java entrypoints.
    let java_mods = places.game.join("java-mods");
    fs::create_dir_all(&java_mods)
        .map_err(|e| format!("could not prepare the Java mods folder: {e}"))?;
    let file_name = Path::new(name)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{}.jar", safe_name(&identity.id)));
    let stem = Path::new(&file_name)
        .file_stem()
        .map(|value| safe_name(&value.to_string_lossy()))
        .unwrap_or_else(|| safe_name(&identity.id));
    let destination = unique(&java_mods, &stem, ".jar");
    copy_file(path, &destination)
        .map_err(|e| format!("could not preserve Fabric mod {name}: {e}"))?;
    let installed_stem = destination.file_stem().map(|value| value.to_string_lossy().into_owned()).unwrap_or_else(|| stem.clone());
    let nested_directory = destination.with_file_name(format!("{installed_stem}.libraries"));
    if !metadata.jars.is_empty() {
        if let Err(error) = metadata.extract_nested_jars(path, &nested_directory) {
            let _ = fs::remove_file(&destination);
            return Err(format!("could not extract nested libraries from {name}: {error}"));
        }
    }
    // Keep the validated Fabric metadata beside the untouched JAR for dependency resolution
    // and the future bytecode host. This is an inspection record, not proof the mod can run.
    let metadata_path = destination.with_extension("fabric.json");
    if let Err(error) = fs::write(&metadata_path, raw_metadata.as_bytes()) {
        let _ = fs::remove_file(&destination);
        let _ = fs::remove_dir_all(&nested_directory);
        return Err(format!("could not save metadata for {name}: {error}"));
    }

    let mut inspected = Vec::new();
    if let Ok(entries) = fs::read_dir(&java_mods) {
        for entry in entries.flatten() {
            let sidecar = entry.path();
            if sidecar.extension().is_some_and(|ext| ext == "json")
                && sidecar.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".fabric.json"))
                && let Ok(text) = fs::read_to_string(sidecar)
                && let Ok(found) = sunrise_mod_package::fabric::Metadata::parse(&text)
            {
                inspected.push(found);
            }
        }
    }
    let platform = std::collections::BTreeMap::from([
        ("minecraft".to_owned(), "26.3".to_owned()),
    ]);
    let resolution = sunrise_mod_package::fabric::resolve_with_platform(&inspected, &platform);
    let missing: Vec<&str> = resolution.missing_required.iter()
        .filter(|issue| issue.owner == metadata.id)
        .map(|issue| issue.dependency.as_str())
        .collect();
    let incompatible: Vec<&str> = resolution.incompatible_required.iter()
        .filter(|issue| issue.owner == metadata.id)
        .map(|issue| issue.dependency.as_str())
        .collect();
    let conflicts: Vec<&str> = resolution.conflicts.iter()
        .filter(|issue| issue.owner == metadata.id)
        .map(|issue| issue.dependency.as_str())
        .collect();
    let mut notes = Vec::new();
    if !missing.is_empty() {
        notes.push(format!("Missing required mods: {}", missing.join(", ")));
    }
    if !incompatible.is_empty() {
        notes.push(format!("Installed versions do not satisfy: {}", incompatible.join(", ")));
    }
    if !conflicts.is_empty() {
        notes.push(format!("Declares conflicts with installed mods: {}", conflicts.join(", ")));
    }
    let dependency_note = if notes.is_empty() { String::new() } else { format!(" {}", notes.join(". ") + ".") };
    let entrypoint_count: usize = metadata.entrypoints.values().map(Vec::len).sum();
    let mixin_count: usize = mixin_configs.iter().map(|config| config.common.len() + config.client.len() + config.server.len()).sum();
    let access_rule_count = access_widener.as_ref().map_or(0, |widener| widener.entries.len());
    let nested_jar_count = metadata.jars.len();
    let code_inventory = sunrise_port_pack::jar::inspect_code(path).ok();
    let code_features = code_inventory.as_ref().map(|code| {
        code.features.iter().map(|(feature, count)| feature.describe(*count)).collect::<Vec<_>>().join(", ")
    }).filter(|summary| !summary.is_empty());
    let code_note = code_features.map_or_else(
        || " Static Java class feature inventory unavailable.".to_owned(),
        |summary| format!(" Static code inventory: {summary}."),
    );
    Ok(Installed {
        kind: Kind::Mod,
        message: format!(
            "Java Fabric mod \"{}\" imported with {entrypoint_count} entrypoint(s), {mixin_count} Mixin class(es), {access_rule_count} access-widener rule(s), and {nested_jar_count} nested library JAR(s) inspected/extracted.{dependency_note} Original JAR and fabric.json saved in java-mods; the embedded Fabric runtime will load it on the next launch, subject to API compatibility.",
            metadata.id
        ),
        path: Some(destination),
    })
}

/// Unpack the archive's entries under `prefix` into the new folder `to` (through `to.part`),
/// leaving out entries named in `skip` and any whose path would leave the folder.
fn extract_into(path: &Path, prefix: &str, to: &Path, skip: &[&str]) -> io::Result<()> {
    let part = sibling(to, ".part");
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part)?;
    let mut archive = zip::ZipArchive::new(File::open(path)?).map_err(io::Error::other)?;
    let prefix = Path::new(prefix.trim_end_matches('/'));
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        // enclosed_name: no absolute paths and no `..`.
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let Ok(rel) = name.strip_prefix(prefix) else {
            continue;
        };
        if rel.as_os_str().is_empty()
            || rel
                .file_name()
                .is_some_and(|f| skip.iter().any(|s| f == *s))
        {
            continue;
        }
        let out = part.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        io::copy(&mut entry, &mut File::create(&out)?)?;
    }
    fs::rename(&part, to)
}

/// What the inbox is doing, for a note on screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The activity is still copying the file in.
    Receiving {
        name: String,
        bytes: u64,
    },
    Installing {
        name: String,
    },
    Done(Installed),
    Failed {
        name: String,
        error: String,
    },
}

/// The inbox, installed from one file at a time on a worker.
pub struct Inbox {
    dir: PathBuf,
    places: Places,
    running: Option<(String, JoinHandle<Result<Installed, String>>)>,
}

impl Inbox {
    pub fn new(dir: PathBuf, places: Places) -> Self {
        Self {
            dir,
            places,
            running: None,
        }
    }

    /// Look at the inbox (a few times a second at most): finish or start an import, or say what
    /// is arriving. None when nothing is happening.
    pub fn poll(&mut self) -> Option<Event> {
        if let Some((name, handle)) = &self.running {
            if !handle.is_finished() {
                return Some(Event::Installing { name: name.clone() });
            }
            let (name, handle) = self.running.take()?;
            return Some(
                match handle
                    .join()
                    .unwrap_or_else(|_| Err(format!("the import of {name} stopped")))
                {
                    Ok(installed) => Event::Done(installed),
                    Err(error) => Event::Failed { name, error },
                },
            );
        }
        let mut receiving = None;
        let mut entries: Vec<_> = fs::read_dir(&self.dir).ok()?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(arriving) = name.strip_suffix(".part") {
                let bytes = entry.metadata().map_or(0, |m| m.len());
                receiving = Some(Event::Receiving {
                    name: arriving.to_owned(),
                    bytes,
                });
                continue;
            }
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let (path, places, shown) = (entry.path(), self.places.clone(), name.clone());
            let handle = std::thread::Builder::new()
                .name("sunrise-import".into())
                .spawn(move || {
                    let result = install(&path, &shown, &places);
                    let _ = fs::remove_file(&path);
                    result
                })
                .ok()?;
            self.running = Some((name.clone(), handle));
            return Some(Event::Installing { name });
        }
        receiving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sunrise-import-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lists_and_removes_only_valid_modrinth_profiles() {
        let dir = scratch("profiles");
        let root = dir.join("java-modpacks");
        let profile = root.join("cozy");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join("modrinth.index.json"), br#"{
            "formatVersion":1,"game":"minecraft","versionId":"cozy","name":"Cozy Pack",
            "summary":"A test profile","files":[],"dependencies":{"minecraft":"26.3"}
        }"#).unwrap();
        fs::create_dir_all(root.join("not-a-profile")).unwrap();
        let profiles = list_modpack_profiles(&dir).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, "cozy");
        assert_eq!(profiles[0].name, "Cozy Pack");
        assert_eq!(profiles[0].minecraft_version, "26.3");
        assert_eq!(profiles[0].dependencies.get("minecraft").map(String::as_str), Some("26.3"));
        fs::write(dir.join("active-java-modpack.txt"), "cozy\\n").unwrap();
        assert!(remove_modpack_profile(&dir, "../cozy").is_err());
        remove_modpack_profile(&dir, "cozy").unwrap();
        assert!(!profile.exists());
        assert!(!dir.join("active-java-modpack.txt").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archives_are_told_apart_by_what_they_hold() {
        let dir = scratch("classify");
        let cases: &[(&str, &[(&str, &[u8])], Kind, &str)] = &[
            (
                "pack.zip",
                &[("pack.mcmeta", b"{}"), ("assets/a.png", b"")],
                Kind::ResourcePack,
                "",
            ),
            (
                "nested.zip",
                &[("Faithful/pack.mcmeta", b"{}")],
                Kind::ResourcePack,
                "Faithful/",
            ),
            (
                "datapack.zip",
                &[
                    ("pack.mcmeta", b"{}"),
                    ("data/show/function/build.mcfunction", b""),
                ],
                Kind::DataPack,
                "",
            ),
            (
                "both.zip",
                &[
                    ("Both/pack.mcmeta", b"{}"),
                    ("Both/data/x/function/f.mcfunction", b""),
                    ("Both/assets/x/lang/en_us.json", b"{}"),
                ],
                Kind::ResourcePack,
                "Both/",
            ),
            (
                "world.zip",
                &[
                    ("My World/level.dat", b""),
                    ("My World/region/r.0.0.mca", b""),
                ],
                Kind::World,
                "My World/",
            ),
            (
                "bsl.zip",
                &[("shaders/composite.fsh", b"")],
                Kind::ShaderPack,
                "",
            ),
            (
                "deep.zip",
                &[("BSL/shaders/final.fsh", b"")],
                Kind::ShaderPack,
                "BSL/",
            ),
            (
                "res.zip",
                &[("26.3/sunrise-resources.json", b"{}")],
                Kind::Resources,
                "26.3/",
            ),
            (
                "m.zip",
                &[("sunrise-mod.toml", b""), ("mod.wasm", b"")],
                Kind::Mod,
                "",
            ),
            (
                "cozy.mrpack",
                &[(
                    "modrinth.index.json",
                    br#"{"formatVersion":1,"game":"minecraft","versionId":"cozy","name":"Cozy","files":[],"dependencies":{"minecraft":"26.3"}}"#,
                )],
                Kind::Modpack,
                "",
            ),
            (
                "driver.adpkg",
                &[
                    (
                        "meta.json",
                        br#"{"name":"Turnip","libraryName":"vulkan.ad07XX.so"}"#,
                    ),
                    ("vulkan.ad07XX.so", b""),
                ],
                Kind::GpuDriver,
                "",
            ),
            (
                "nested-driver.zip",
                &[(
                    "Turnip/meta.json",
                    br#"{"name":"Turnip","libraryName":"vulkan.ad07XX.so"}"#,
                )],
                Kind::GpuDriver,
                "Turnip/",
            ),
            (
                "fake-driver.zip",
                &[("meta.json", b"{}")],
                Kind::Unknown,
                "",
            ),
            ("notes.zip", &[("readme.txt", b"")], Kind::Unknown, ""),
        ];
        for (name, files, kind, prefix) in cases {
            let path = dir.join(name);
            zip_of(&path, files);
            assert_eq!(classify(&path), (*kind, prefix.to_string()), "{name}");
        }
        fs::write(dir.join("addon.mcaddon"), b"").unwrap();
        assert_eq!(classify(&dir.join("addon.mcaddon")).0, Kind::Bedrock);
        fs::write(dir.join("plain.txt"), b"hello").unwrap();
        assert_eq!(classify(&dir.join("plain.txt")).0, Kind::Unknown);
    }

    #[test]
    fn imports_land_where_the_game_reads_them_without_overwriting() {
        let dir = scratch("install");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("private/resources"),
        };
        let pack = dir.join("Faithful 32x.zip");
        zip_of(&pack, &[("pack.mcmeta", b"{}")]);
        let first = install(&pack, "Faithful 32x.zip", &places).unwrap();
        assert_eq!(first.kind, Kind::ResourcePack);
        install(&pack, "Faithful 32x.zip", &places).unwrap();
        assert!(places.game.join("resourcepacks/Faithful 32x.zip").is_file());
        assert!(
            places
                .game
                .join("resourcepacks/Faithful 32x (2).zip")
                .is_file()
        );

        let world = dir.join("w.zip");
        zip_of(
            &world,
            &[
                ("Castle/level.dat", b"L"),
                ("Castle/session.lock", b""),
                ("Castle/region/r.0.0.mca", b"R"),
            ],
        );
        install(&world, "w.zip", &places).unwrap();
        let castle = places.game.join("saves/Castle");
        assert_eq!(fs::read(castle.join("level.dat")).unwrap(), b"L");
        assert_eq!(fs::read(castle.join("region/r.0.0.mca")).unwrap(), b"R");
        assert!(!castle.join("session.lock").exists());

        let evil = dir.join("evil.zip");
        zip_of(&evil, &[("level.dat", b""), ("../escaped.txt", b"x")]);
        install(&evil, "evil.zip", &places).unwrap();
        assert!(!places.game.join("saves/escaped.txt").exists());
        assert!(!places.game.join("escaped.txt").exists());

        assert!(install(&dir.join("addon.mcaddon"), "addon.mcaddon", &places).is_err());
    }

    #[test]
    fn a_picture_comes_out_of_the_inbox_at_any_size() {
        let dir = scratch("picture");
        assert!(picture_in(&dir).is_none());
        fs::write(dir.join("big.png.part"), b"arriving").unwrap();
        assert!(picture_in(&dir).is_none());
        fs::remove_file(dir.join("big.png.part")).unwrap();
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 24, 16);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255; 24 * 16 * 4]).unwrap();
        }
        fs::write(dir.join("0.png"), &png_bytes).unwrap();
        let (w, h, pixels) = picture_in(&dir).unwrap().unwrap();
        assert_eq!((w, h, pixels.len()), (24, 16, 24 * 16 * 4));
        assert!(picture_in(&dir).is_none(), "taken out of the inbox");
        fs::write(dir.join("photo.jpg"), b"not a png").unwrap();
        assert_eq!(
            picture_in(&dir).unwrap().unwrap_err(),
            "photo.jpg is not a PNG"
        );
        assert!(picture_in(&dir).is_none(), "taken out of the inbox");
    }

    #[test]
    fn a_png_skin_goes_to_the_skins_folder() {
        let dir = scratch("skin");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        let image = |width: u32, height: u32| {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![255; (width * height * 4) as usize])
                .unwrap();
            writer.finish().unwrap();
            out
        };
        // The picker's copy may have no extension.
        let legacy = dir.join("old skin");
        fs::write(&legacy, image(64, 32)).unwrap();
        assert_eq!(classify(&legacy).0, Kind::Skin);
        let done = install(&legacy, "old skin", &places).unwrap();
        assert_eq!(done.kind, Kind::Skin);
        let to = places.game.join("skins/old skin.png");
        assert_eq!(done.path.as_deref(), Some(to.as_path()));
        assert_eq!(fs::read(&to).unwrap(), fs::read(&legacy).unwrap());
        let photo = dir.join("photo.png");
        fs::write(&photo, image(16, 16)).unwrap();
        let error = install(&photo, "photo.png", &places).unwrap_err();
        assert!(error.contains("not a skin"), "{error}");
        assert!(!places.game.join("skins/photo.png").exists());
    }

    #[test]
    fn resources_of_another_version_leave_the_old_ones() {
        let dir = scratch("resources");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        fs::create_dir_all(&places.resources).unwrap();
        fs::write(places.resources.join("old.txt"), b"old").unwrap();
        let wrong = dir.join("wrong.zip");
        zip_of(
            &wrong,
            &[("sunrise-resources.json", br#"{"data_version": 1}"#)],
        );
        assert!(install(&wrong, "wrong.zip", &places).is_err());
        assert!(places.resources.join("old.txt").is_file());
        let right = dir.join("right.zip");
        let manifest = format!(r#"{{"data_version": {}}}"#, sunrise_world::DATA_VERSION);
        zip_of(
            &right,
            &[
                ("26.3/sunrise-resources.json", manifest.as_bytes()),
                ("26.3/facts.json", b"[]"),
            ],
        );
        let done = install(&right, "right.zip", &places).unwrap();
        assert_eq!(done.kind, Kind::Resources);
        assert!(places.resources.join("facts.json").is_file());
        assert!(!places.resources.join("old.txt").exists());
    }

    /// #1065: Starling 0.8.0's prepared resources, with their pack.mcmeta, are the game's files, not a
    /// resource pack; their manifest takes Sunrise's name for the next start to prepare them again.
    #[test]
    fn starling_0_8_resources_import_as_the_games_files() {
        let dir = scratch("resources-0-8");
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        let zip = dir.join("game-files.zip");
        let manifest = format!(r#"{{"data_version": {}}}"#, sunrise_world::DATA_VERSION);
        zip_of(
            &zip,
            &[
                ("26.3/horizon-resources.json", manifest.as_bytes()),
                ("26.3/pack.mcmeta", br#"{"pack": {}}"#),
                ("26.3/assets/minecraft/sounds.json", b"{}"),
            ],
        );
        assert_eq!(classify(&zip).0, Kind::Resources);
        let done = install(&zip, "game-files.zip", &places).unwrap();
        assert_eq!(done.kind, Kind::Resources);
        assert!(done.message.contains("older Starling"));
        assert!(places.resources.join("sunrise-resources.json").is_file());
        assert!(!places.resources.join(HORIZON_RESOURCES).exists());
        assert!(places.game.join("resourcepacks").read_dir().is_err());
        // The launcher's import takes the same zip as the game's files too.
        let resources = dir.join("launcher-resources");
        let message = install_resources_zip(&zip, &resources).unwrap().unwrap();
        assert!(message.contains("older Starling"));
        assert!(resources.join("assets/minecraft/sounds.json").is_file());
    }

    #[test]
    fn the_inbox_waits_for_complete_files_and_empties_itself() {
        let dir = scratch("inbox");
        let inbox_dir = dir.join("inbox");
        fs::create_dir_all(&inbox_dir).unwrap();
        let places = Places {
            game: dir.join("game"),
            resources: dir.join("resources"),
        };
        let mut inbox = Inbox::new(inbox_dir.clone(), places.clone());
        assert_eq!(inbox.poll(), None);
        fs::write(inbox_dir.join("pack.zip.part"), b"half").unwrap();
        assert!(matches!(
            inbox.poll(),
            Some(Event::Receiving { bytes: 4, .. })
        ));
        fs::remove_file(inbox_dir.join("pack.zip.part")).unwrap();
        zip_of(&inbox_dir.join("pack.zip"), &[("pack.mcmeta", b"{}")]);
        assert!(matches!(inbox.poll(), Some(Event::Installing { .. })));
        let done = loop {
            match inbox.poll() {
                Some(Event::Installing { .. }) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                other => break other,
            }
        };
        assert!(matches!(
            done,
            Some(Event::Done(Installed {
                kind: Kind::ResourcePack,
                ..
            }))
        ));
        assert!(!inbox_dir.join("pack.zip").exists());
        assert!(places.game.join("resourcepacks/pack.zip").is_file());
    }
}
