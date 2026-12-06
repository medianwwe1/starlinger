//! Sunrise on Android (Starling): the cdylib's entry points.
//!
//! The crate root of sunrise-android (crates/sunrise-android/Cargo.toml). Android and the JVM look
//! these up by name in the library, so they live here, in the library that is linked last; each
//! one calls `sunrise_client::android`, where the game's Android hooks and its start-up are.
#![cfg(target_os = "android")]

use winit::platform::android::activity::AndroidApp;

/// NativeActivity's entry point (the manifest's `android.app.func_name`): the game of this
/// library, or of the build with native mods StarlingActivity loaded in its place.
///
/// # Safety
///
/// NativeActivity's call: an `ANativeActivity` and its saved state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn starling_on_create(
    activity: *mut std::ffi::c_void,
    saved: *mut std::ffi::c_void,
    saved_size: usize,
) {
    // SAFETY: NativeActivity's own arguments, passed on.
    unsafe { sunrise_client::android::on_create(activity, saved, saved_size) }
}

/// android-activity's entry point calls it on the game's thread.
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    sunrise_client::android::main(app, install_platform, start);
}

/// What the desktop's mod host installs before the engine starts (sunrise-mod-host's `main_with`),
/// in its order: the Mods button, the mods' instrumentation, the engine platform socket and the
/// render points. The phone starts the engine from here instead of through `main_with`; without
/// these the game stops at its first mod guard ("engine platform socket is not installed").
fn install_platform() -> Result<(), String> {
    register_parts();
    // Starling: a pack's recipe file of an unregistered serializer is left out, not the world.
    sunrise_client::crafting::LENIENT_RECIPE_FILES
        .store(true, std::sync::atomic::Ordering::Relaxed);
    sunrise_mod_host::install_platform()?;
    mod_render::render::install();
    Ok(())
}

/// Sunrise's in-game parts Starling ships, registered before the game reads them, as the official
/// desktop game does (sunrise-official's `register`): the performance overlay (Sunrise Settings,
/// Extras, Performance Overlay) and auto-reconnect. Then Starling's own (crates/starling-platform).
fn register_parts() {
    use sunrise_hooks::{hud, lang, pages, settings};
    let results = [
        sunrise_hooks::register(&sunrise_reconnect::HOOKS),
        sunrise_hooks::register(&sunrise_perf_overlay::HOOKS),
        settings::register(&sunrise_reconnect::SETTING),
        settings::register(&sunrise_perf_overlay::SETTING),
        lang::register(sunrise_reconnect::LANG),
        pages::register(&sunrise_reconnect::SECTION),
        hud::register(&sunrise_perf_overlay::LAYER),
    ];
    for result in results.into_iter().chain(starling_platform::register()) {
        if let Err(e) = result {
            log::warn!("Starling: an in-game part did not register: {e}");
        }
    }
}

/// Where the native mod libraries for this game build are, in the app's own storage
/// (`SUNRISE_PRIVATE`): `native-mods.json`, each mod's library, and each mod's package in
/// `sunrise-native-mods/<id>/`, as the desktop keeps them beside its fixed executable.
const NATIVE_LIBRARIES: &str = "native-libs";

/// The engine's start with the native mod libraries of [`NATIVE_LIBRARIES`], loaded as the
/// desktop's fixed executable loads the ones beside it (sunrise-mod-host's `open`, then
/// `load_code`). A build of this library with native mods compiled in
/// (packaging/android/native_build.sh) has none in that folder.
fn start(startup: sunrise_client::entry::Startup) {
    start_java_mod_runtime();
    let (entries, native) = native_libraries();
    sunrise_client::entry::start(
        native,
        move |native, launch| sunrise_mod_host::load_code(entries, native, launch),
        startup,
    );
}


/// Starts the embedded OpenJDK runtime and Fabric Loader for imported Fabric JARs.
/// Knot discovers mods from java-mods, applies Mixin and class tweakers, then invokes entrypoints.
fn start_java_mod_runtime() {
    use std::path::PathBuf;

    let game_directory = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            log::warn!("Java runtime: cannot resolve the active game directory: {error}");
            return;
        }
    };
    let profile = match std::fs::read_to_string(game_directory.join("active-java-modpack.txt")) {
        Ok(value) => {
            let id = value.trim();
            if id.is_empty()
                || id.len() > 96
                || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            {
                log::error!("Java runtime: active modpack marker contains an invalid profile ID");
                return;
            }
            let root = game_directory.join("java-modpacks");
            let root_metadata = match std::fs::symlink_metadata(&root) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => metadata,
                _ => {
                    log::error!("Java runtime: active modpack folder is missing or unsafe");
                    return;
                }
            };
            let _ = root_metadata;
            let selected = root.join(id);
            match std::fs::symlink_metadata(&selected) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => selected,
                _ => {
                    log::error!("Java runtime: active modpack profile {id} is missing or unsafe");
                    return;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => game_directory.clone(),
        Err(error) => {
            log::error!("Java runtime: cannot read active modpack selection: {error}");
            return;
        }
    };
    let game_version = match std::fs::read_to_string(profile.join(sunrise_mod_package::mrpack::MANIFEST)) {
        Ok(text) => {
            let manifest = match sunrise_mod_package::mrpack::Manifest::parse(&text) {
                Ok(manifest) => manifest,
                Err(error) => {
                    log::error!("Java runtime: invalid selected modpack manifest: {error}");
                    return;
                }
            };
            match manifest.dependencies.get("minecraft") {
                Some(version) => version.clone(),
                None => {
                    log::error!("Java runtime: selected modpack does not declare a Minecraft version");
                    return;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && profile == game_directory => "26.3".to_owned(),
        Err(error) => {
            log::error!("Java runtime: cannot read selected modpack manifest: {error}");
            return;
        }
    };
    if !matches!(game_version.as_str(), "26.3" | "1.21.1" | "1.20.1") {
        log::error!("Java runtime: Minecraft {game_version} has no Fabric compatibility profile");
        return;
    }
    log::info!(
        "Java runtime: resolving Fabric mods for Minecraft {game_version} from {}",
        profile.display()
    );
    let artifacts = match sunrise_mod_package::java_classpath::discover_mod_artifacts(&profile) {
        Ok(artifacts) => artifacts,
        Err(error) => {
            log::warn!("Java runtime: installed JAR validation failed: {error}");
            return;
        }
    };
    if artifacts.is_empty() {
        return;
    }
    match sunrise_mod_package::fabric_preflight::validate_transform_resources(&profile, &artifacts) {
        Ok(report) => log::info!(
            "Fabric preflight: validated {} Mixin config(s), {} Mixin class(es), and {} access-widener rule(s); Knot will apply transformations before mod entrypoints.",
            report.mixin_configs,
            report.mixin_classes,
            report.access_widener_rules,
        ),
        Err(error) => {
            log::warn!("Fabric preflight: Java mods are not ready to launch: {error}");
            return;
        }
    }
    let Some(private) = std::env::var_os("SUNRISE_PRIVATE").map(PathBuf::from) else {
        log::warn!("Java runtime: app-private storage is unavailable");
        return;
    };
    let Some(runtime) = starling_account::java::android_runtime(std::env::consts::ARCH) else {
        log::warn!("Java runtime: no OpenJDK build for {}", std::env::consts::ARCH);
        return;
    };
    let runtime_home = private.join("java-runtime");
    log::info!(
        "Java runtime: preparing embedded OpenJDK 25 for {} imported mod JAR(s)",
        artifacts.len()
    );
    let progress = |done: u64, total: u64| {
        const STEP: u64 = 5 * 1024 * 1024;
        if done == total || done % STEP < 64 * 1024 {
            log::info!("Java runtime: OpenJDK download {done}/{total} bytes");
        }
    };
    if let Err(error) = starling_account::java::install(
        runtime,
        &runtime_home,
        &progress,
        &|| false,
    ) {
        log::warn!("Java runtime: OpenJDK could not be installed: {error}");
        return;
    }

    let metadata: Vec<_> = artifacts.iter().map(|artifact| artifact.metadata.clone()).collect();
    let platform_versions = [
        ("minecraft", game_version.as_str()),
        ("java", "25"),
        ("fabricloader", "0.20.1"),
    ]
    .into_iter()
    .map(|(id, version)| (id.to_owned(), version.to_owned()))
    .collect();
    let resolution = sunrise_mod_package::fabric::resolve_with_platform(&metadata, &platform_versions);
    if let Some(issue) = resolution.missing_required.first() {
        log::error!(
            "Fabric dependency preflight failed: {} requires {} ({}); install the missing dependency before launching this profile",
            issue.owner,
            issue.dependency,
            issue.requirement
        );
        return;
    }
    if let Some(issue) = resolution.incompatible_required.first() {
        log::warn!(
            "Fabric dependencies: {} requires {} {}, but platform provides {}",
            issue.owner,
            issue.dependency,
            issue.requirement,
            issue.installed
        );
        return;
    }
    for issue in &resolution.incompatible_optional {
        log::info!(
            "Fabric dependencies: optional platform dependency {} for {} requires {}, platform provides {}",
            issue.dependency,
            issue.owner,
            issue.requirement,
            issue.installed
        );
    }
    if let Some(issue) = resolution.conflicts.first() {
        log::warn!(
            "Fabric dependencies: {} {} {}",
            issue.owner,
            issue.relation,
            issue.dependency
        );
        return;
    }
    if let Some(cycle) = resolution.cycles.first() {
        log::warn!("Fabric dependencies: dependency cycle {}", cycle.join(" -> "));
        return;
    }
    if let Some(id) = resolution.duplicate_ids.first() {
        log::warn!("Fabric dependencies: duplicate mod id {id}");
        return;
    }
    for issue in &resolution.missing_optional {
        log::info!(
            "Fabric dependencies: optional dependency {} for {} is not installed",
            issue.dependency,
            issue.owner
        );
    }

    let fabric_runtime = private.join("fabric-runtime");
    let loader_jar = fabric_runtime.join("fabric-loader.jar");
    let provider_jar = fabric_runtime.join("median-edge-fabric-provider.jar");
    let runtime_libraries = [
        "asm-9.10.1.jar",
        "asm-analysis-9.10.1.jar",
        "asm-commons-9.10.1.jar",
        "asm-tree-9.10.1.jar",
        "asm-util-9.10.1.jar",
        "sponge-mixin-0.17.5+mixin.0.8.7.jar",
    ];
    if !loader_jar.is_file() || !provider_jar.is_file()
        || std::fs::read_to_string(fabric_runtime.join("fabric-runtime.version"))
            .map(|version| version.trim() != "0.20.1-median-edge-6")
            .unwrap_or(true)
        || runtime_libraries.iter().any(|name| !fabric_runtime.join(name).is_file())
    {
        log::warn!("Fabric runtime: packaged Loader, provider, or transformation libraries are missing");
        return;
    }
    let mut classpath = vec![loader_jar, provider_jar.clone()];
    classpath.extend(runtime_libraries.iter().map(|name| fabric_runtime.join(name)));
    let mut plan_mods = Vec::new();
    for id in &resolution.order {
        let Some(artifact) = artifacts.iter().find(|artifact| artifact.id == *id) else {
            log::warn!("Fabric dependencies: resolved mod {id} has no installed JAR");
            return;
        };
        let entrypoints: serde_json::Map<String, serde_json::Value> = artifact
            .metadata
            .entrypoints
            .iter()
            .map(|(group, values)| {
                let entries = values
                    .iter()
                    .map(|entry| match entry {
                        sunrise_mod_package::fabric::EntryPoint::Class(class) => {
                            serde_json::json!({"value": class})
                        }
                        sunrise_mod_package::fabric::EntryPoint::Adapter { value, adapter } => {
                            serde_json::json!({"value": value, "adapter": adapter})
                        }
                    })
                    .collect();
                (group.clone(), serde_json::Value::Array(entries))
            })
            .collect();
        plan_mods.push(serde_json::json!({
            "id": artifact.id,
            "version": artifact.version,
            "jar": artifact.jar,
            "nested_jars": artifact.nested_jars,
            "depends": artifact.metadata.depends,
            "recommends": artifact.metadata.recommends,
            "conflicts": artifact.metadata.conflicts,
            "breaks": artifact.metadata.breaks,
            "entrypoints": entrypoints,
            "mixins": artifact.metadata.mixins,
            "access_widener": artifact.metadata.access_widener,
        }));
    }

    let runtime_plan = serde_json::json!({
        "schema_version": 1,
        "runtime": "android-openjdk",
        "java_version": "25",
        "game_version": game_version,
        "fabric_loader_version": "0.20.1",
        "game_provider": "io.github.medianwwe1.mediansedge.fabric.MedianFabricGameProvider",
        "mapping_namespace": "named",
        "transformers": ["mixin", "class_tweaker_access_widener"],
        "fabric_api": {
            "modules": ["fabric-api-base", "fabric-lifecycle-events-v1"],
            "support": "base_events_and_client_tick_only"
        },
        "loader_state": "fabric_loader_0.20.1_initializing",
        "mod_order": resolution.order,
        "mods": plan_mods,
        "classpath_entries": classpath.len(),
    });
    let plan_path = private.join("fabric-runtime-plan.json");
    if let Err(error) = std::fs::write(
        &plan_path,
        serde_json::to_vec_pretty(&runtime_plan).unwrap_or_default(),
    ) {
        log::warn!(
            "Fabric runtime: could not save resolved runtime plan {}: {error}",
            plan_path.display()
        );
    }
    log::info!(
        "Fabric dependency preflight: inspected {} installed mod(s); Fabric Loader resolves final and nested-JAR order with {} runtime libraries",
        resolution.order.len(),
        classpath.len()
    );
    let native_library_dir = sunrise_client::android::library_dir();
    match sunrise_mod_runtime::java_runtime::start_and_launch_fabric(
        &runtime_home,
        native_library_dir.as_deref(),
        &classpath,
        &profile,
        &provider_jar,
        &game_version,
    ) {
        Ok(value) => {
            log::info!(
                "Fabric Loader 0.20.1 initialized in the embedded JVM (probe {value}); {} runtime libraries loaded. Mixin and class-tweaker transformers are active.",
                classpath.len()
            );
            let mut active_plan = runtime_plan;
            active_plan["loader_state"] = serde_json::json!("fabric_loader_0.20.1_active");
            if let Err(error) = std::fs::write(
                &plan_path,
                serde_json::to_vec_pretty(&active_plan).unwrap_or_default(),
            ) {
                log::warn!("Fabric runtime: could not update active plan {}: {error}", plan_path.display());
            }
        }
        Err(error) => {
            log::error!("Fabric Loader initialization failed: {error}");
            let mut failed_plan = runtime_plan;
            failed_plan["loader_state"] = serde_json::json!("fabric_loader_failed");
            let _ = std::fs::write(&plan_path, serde_json::to_vec_pretty(&failed_plan).unwrap_or_default());
        }
    }
}

/// The native mod libraries of [`NATIVE_LIBRARIES`], checked and opened, with their packages. Each
/// was built for this exact game build (its `sunrise_native_build`). A folder that does not check
/// out is left out with a line in logcat, and the game starts without those mods.
fn native_libraries() -> (
    Vec<mod_platform::ModEntry>,
    sunrise_mod_package::runtime::Runtime,
) {
    let Some(private) = std::env::var_os("SUNRISE_PRIVATE") else {
        return Default::default();
    };
    // Starling: a mod deleted or turned off since they were made stays shut.
    sunrise_client::android::follow_native_libs();
    let folder = std::path::PathBuf::from(private).join(NATIVE_LIBRARIES);
    if !folder.join("native-mods.json").is_file() {
        return Default::default();
    }
    let opened = match sunrise_mod_host::open(&folder) {
        Ok(opened) => opened,
        Err(error) => {
            sunrise_client::android::warn(&format!("native mods left out: {error}"));
            return Default::default();
        }
    };
    match sunrise_mod_host::packages_beside(&folder, opened.built) {
        Ok(native) => {
            sunrise_client::android::set_native_libs_opened(
                opened.built.iter().map(|built| built.id).collect(),
            );
            (opened.entries, native)
        }
        Err(error) => {
            // Their patch copies are installed already; none of their hooks will be called.
            sunrise_client::android::warn(&format!("native mods left out: {error}"));
            Default::default()
        }
    }
}

/// `StarlingActivity.onStorage`, called on the UI thread before the game's thread starts.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_StarlingActivity_onStorage(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    folder: jni::objects::JString,
) {
    if folder.is_null() {
        return;
    }
    if let Ok(folder) = env.get_string(&folder) {
        sunrise_client::android::set_shared_folder(String::from(folder).into());
    }
}

/// `StarlingActivity.nativeDocumentResult`: the launcher's file picker answered (request 4101).
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_StarlingActivity_nativeDocumentResult(
    env: jni::JNIEnv,
    activity: jni::objects::JObject,
    request: i32,
    result: i32,
    uri: jni::objects::JString,
) {
    sunrise_client::ha_launcher::document_result(env, activity, request, result, uri);
}

/// `StarlingActivity.onImeHeight` (packaging/android/java), called on the UI thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_StarlingActivity_onImeHeight(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
    pixels: i32,
) {
    sunrise_client::android::set_ime_height(pixels);
}

/// `StarlingActivity.onSafeInsets` (packaging/android/java), called on the UI thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_StarlingActivity_onSafeInsets(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) {
    sunrise_client::android::set_safe_insets([left, top, right, bottom]);
}

/// `TextMirror.onMirrorEdit`, called on the UI thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_TextMirror_onMirrorEdit(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    text: jni::objects::JString,
    cursor: i32,
    anchor: i32,
    generation: i32,
) {
    let Ok(text) = env.get_string(&text) else {
        return;
    };
    sunrise_client::android::mirror_edit(String::from(text), cursor, anchor, generation);
}

/// `TextMirror.onMirrorAction`, called on the UI thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_TextMirror_onMirrorAction(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
) {
    sunrise_client::android::mirror_action();
}

/// `TextMirror.onMirrorKey`, called on the UI thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_TextMirror_onMirrorKey(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
    code: i32,
) {
    sunrise_client::android::mirror_key(code);
}

/// `StarlingActivity.onPointerCaptureLost`, called on the UI thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_StarlingActivity_onPointerCaptureLost(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
) {
    sunrise_client::android::note_pointer_capture_lost();
}

/// The system diagnostics window calls this on its worker, without starting the game.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_DiagnosticsActivity_makeReport(
    mut env: jni::JNIEnv,
    activity: jni::objects::JObject,
    private: jni::objects::JString,
    game: jni::objects::JString,
    export: jni::sys::jboolean,
) -> jni::sys::jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let private = std::path::PathBuf::from(String::from(
                env.get_string(&private).map_err(|e| e.to_string())?,
            ));
            let game = std::path::PathBuf::from(String::from(
                env.get_string(&game).map_err(|e| e.to_string())?,
            ));
            sunrise_client::android::recovery_report(
                &mut env,
                &activity,
                &private,
                &game,
                export != 0,
            )
        },
    ))
    .unwrap_or_else(|_| Err("Diagnostic worker failed".into()));
    match result {
        Ok(text) => env
            .new_string(text)
            .map_or(std::ptr::null_mut(), |text| text.into_raw()),
        Err(error) => {
            let _ = env.throw_new("java/io/IOException", error);
            std::ptr::null_mut()
        }
    }
}


/// Converts one Java string argument without panicking across JNI.
fn java_mod_bridge_string(env: &mut jni::JNIEnv, value: &jni::objects::JString) -> Result<String, String> {
    if value.is_null() { return Err("Java mod bridge received a null string".into()); }
    env.get_string(value).map(String::from).map_err(|error| error.to_string())
}

/// JavaModBridge.nativeStart: create a validated, isolated Rust-side guest session.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_JavaModBridge_nativeStart(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    mod_id: jni::objects::JString,
) -> jni::sys::jstring {
    let result = java_mod_bridge_string(&mut env, &mod_id)
        .and_then(|id| sunrise_mod_runtime::java_bridge::start_mod(&id).map_err(|error| error.to_string()));
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => env.new_string(error).map_or(std::ptr::null_mut(), |value| value.into_raw()),
    }
}

/// JavaModBridge.nativeCommand: validate and apply one JSON guest command.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_JavaModBridge_nativeCommand(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    mod_id: jni::objects::JString,
    command: jni::objects::JString,
) -> jni::sys::jstring {
    let result = java_mod_bridge_string(&mut env, &mod_id).and_then(|id| {
        let command = java_mod_bridge_string(&mut env, &command)?;
        sunrise_mod_runtime::java_bridge::command_mod(&id, command.as_bytes())
            .map_err(|error| error.to_string())
    });
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => env.new_string(error).map_or(std::ptr::null_mut(), |value| value.into_raw()),
    }
}

/// JavaModBridge.nativePollEvent: return the next subscribed engine event as JSON.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_JavaModBridge_nativePollEvent(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    mod_id: jni::objects::JString,
) -> jni::sys::jstring {
    let result = java_mod_bridge_string(&mut env, &mod_id)
        .and_then(|id| sunrise_mod_runtime::java_bridge::poll_guest_event_json(&id)
            .map_err(|error| error.to_string()));
    match result {
        Ok(Some(event)) => env.new_string(event).map_or(std::ptr::null_mut(), |value| value.into_raw()),
        Ok(None) => std::ptr::null_mut(),
        Err(error) => {
            let encoded = serde_json::to_string(&error).unwrap_or_else(|_| "null".to_owned());
            env.new_string(format!(r#"{{"error":{encoded}}}"#))
                .map_or(std::ptr::null_mut(), |value| value.into_raw())
        },
    }
}

/// JavaModBridge.nativeStop: close a guest session.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_juanluci_starling_JavaModBridge_nativeStop(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    mod_id: jni::objects::JString,
) {
    if let Ok(id) = java_mod_bridge_string(&mut env, &mod_id) {
        sunrise_mod_runtime::java_bridge::stop_mod(&id);
    }
}
