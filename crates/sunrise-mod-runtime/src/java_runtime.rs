//! Embedded OpenJDK host for Java mod bytecode and Fabric Loader.
//!
//! The Rust game remains authoritative. Fabric Loader runs in an isolated Java class loader;
//! its custom GameProvider exposes the compatibility facade and invokes mod entrypoints.
use jni::JavaVM;
use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};
use std::{
    ffi::{c_char, c_void, CString},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const PROBE_CLASS: &[u8] = &[
    0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x3d, 0x00, 0x0c, 0x0a, 0x00,
    0x02, 0x00, 0x03, 0x07, 0x00, 0x04, 0x0c, 0x00, 0x05, 0x00, 0x06, 0x01,
    0x00, 0x10, 0x6a, 0x61, 0x76, 0x61, 0x2f, 0x6c, 0x61, 0x6e, 0x67, 0x2f,
    0x4f, 0x62, 0x6a, 0x65, 0x63, 0x74, 0x01, 0x00, 0x06, 0x3c, 0x69, 0x6e,
    0x69, 0x74, 0x3e, 0x01, 0x00, 0x03, 0x28, 0x29, 0x56, 0x07, 0x00, 0x08,
    0x01, 0x00, 0x14, 0x53, 0x74, 0x61, 0x72, 0x6c, 0x69, 0x6e, 0x67, 0x52,
    0x75, 0x6e, 0x74, 0x69, 0x6d, 0x65, 0x50, 0x72, 0x6f, 0x62, 0x65, 0x01,
    0x00, 0x04, 0x43, 0x6f, 0x64, 0x65, 0x01, 0x00, 0x03, 0x72, 0x75, 0x6e,
    0x01, 0x00, 0x03, 0x28, 0x29, 0x49, 0x00, 0x21, 0x00, 0x07, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0x00, 0x05, 0x00, 0x06,
    0x00, 0x01, 0x00, 0x09, 0x00, 0x00, 0x00, 0x11, 0x00, 0x01, 0x00, 0x01,
    0x00, 0x00, 0x00, 0x05, 0x2a, 0xb7, 0x00, 0x01, 0xb1, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x09, 0x00, 0x0a, 0x00, 0x0b, 0x00, 0x01, 0x00, 0x09, 0x00,
    0x00, 0x00, 0x0f, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x10,
    0x2a, 0xac, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

type CreateJavaVm = unsafe extern "system" fn(
    *mut *mut jni::sys::JavaVM,
    *mut *mut c_void,
    *mut c_void,
) -> jni::sys::jint;

struct EmbeddedJvm {
    vm: JavaVM,
    _libraries: Vec<Library>,
    probe_value: i32,
    fabric_started: bool,
    fabric_mods_initialized: bool,
    fabric_tick_failed: bool,
}

impl EmbeddedJvm {
    fn start(
        runtime_home: &Path,
        native_library_dir: Option<&Path>,
        classpath: &[PathBuf],
        system_properties: &[String],
    ) -> Result<Self, String> {
        let mut libraries = Vec::new();

        if let Some(directory) = native_library_dir {
            let cxx = directory.join("libc++_shared.so");
            if cxx.is_file() {
                libraries.push(unsafe { open_global(&cxx)? });
            } else if cfg!(target_os = "android") {
                return Err(format!("Android C++ runtime is missing: {}", cxx.display()));
            }
        }

        let jli_path = runtime_home.join("lib/libjli.so");
        libraries.push(unsafe { open_global(&jli_path)? });

        let jvm_path = [
            runtime_home.join("lib/server/libjvm.so"),
            runtime_home.join("lib/client/libjvm.so"),
        ]
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| format!("OpenJDK VM library is missing under {}", runtime_home.display()))?;
        let jvm_library = unsafe { open_global(&jvm_path)? };
        let create_vm = unsafe {
            *jvm_library
                .get::<CreateJavaVm>(b"JNI_CreateJavaVM\0")
                .map_err(|error| format!("OpenJDK has no JNI_CreateJavaVM: {error}"))?
        };
        libraries.push(jvm_library);

        let temp = runtime_home.join("tmp");
        std::fs::create_dir_all(&temp)
            .map_err(|error| format!("{}: {error}", temp.display()))?;

        let classpath = classpath
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":");
        let mut library_paths = vec![runtime_home.join("lib")];
        if let Some(directory) = native_library_dir {
            library_paths.push(directory.to_path_buf());
        }
        let library_paths = library_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":");

        let mut option_text = vec![
            format!("-Djava.home={}", runtime_home.display()),
            format!("-Djava.class.path={classpath}"),
            format!("-Djava.library.path={library_paths}"),
            format!("-Djava.io.tmpdir={}", temp.display()),
            "-Dfile.encoding=UTF-8".to_owned(),
            "-Xms32m".to_owned(),
            "-Xmx512m".to_owned(),
            "-XX:+UseSerialGC".to_owned(),
            "-XX:-UsePerfData".to_owned(),
            "-XX:-UseContainerSupport".to_owned(),
        ];
        option_text.extend(system_properties.iter().cloned());
        let mut option_strings = option_text
            .iter()
            .map(|value| CString::new(value.as_str()).map_err(|_| "Java VM option contains a NUL byte".to_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut options = option_strings
            .iter_mut()
            .map(|value| jni::sys::JavaVMOption {
                optionString: value.as_ptr() as *mut c_char,
                extraInfo: std::ptr::null_mut::<c_void>(),
            })
            .collect::<Vec<_>>();
        let mut args = jni::sys::JavaVMInitArgs {
            version: 0x000a_0000,
            nOptions: options.len() as jni::sys::jint,
            options: options.as_mut_ptr(),
            ignoreUnrecognized: 1,
        };
        let mut raw_vm = std::ptr::null_mut::<jni::sys::JavaVM>();
        let mut raw_env = std::ptr::null_mut::<jni::sys::JNIEnv>();
        let status = unsafe {
            create_vm(
                &mut raw_vm,
                &mut raw_env as *mut *mut jni::sys::JNIEnv as *mut *mut c_void,
                &mut args as *mut jni::sys::JavaVMInitArgs as *mut c_void,
            )
        };
        if status != 0 || raw_vm.is_null() || raw_env.is_null() {
            return Err(format!("OpenJDK could not create its embedded VM (JNI status {status})"));
        }

        let vm = unsafe { JavaVM::from_raw(raw_vm) }
            .map_err(|error| format!("OpenJDK returned an invalid VM handle: {error}"))?;
        let probe_value = execute_probe(&vm)?;

        Ok(Self {
            vm,
            _libraries: libraries,
            probe_value,
            fabric_started: false,
            fabric_mods_initialized: false,
            fabric_tick_failed: false,
        })
    }
}

unsafe fn open_global(path: &Path) -> Result<Library, String> {
    if !path.is_file() {
        return Err(format!("Java runtime library is missing: {}", path.display()));
    }
    unsafe { Library::open(Some(path), RTLD_NOW | RTLD_GLOBAL) }
        .map_err(|error| format!("Cannot load {}: {error}", path.display()))
}

fn execute_probe(vm: &JavaVM) -> Result<i32, String> {
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Cannot attach game thread to OpenJDK: {error}"))?;
    let loader = env
        .call_static_method(
            "java/lang/ClassLoader",
            "getSystemClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|value| value.l())
        .map_err(|error| format!("Cannot obtain the Java system class loader: {error}"))?;
    let class = env
        .define_class("StarlingRuntimeProbe", &loader, PROBE_CLASS)
        .map_err(|error| format!("The embedded JVM rejected its bytecode probe: {error}"))?;
    env.call_static_method(class, "run", "()I", &[])
        .and_then(|value| value.i())
        .map_err(|error| format!("The embedded JVM could not execute its bytecode probe: {error}"))
}

fn execute_fabric_loader(vm: &JavaVM) -> Result<(), String> {
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Cannot attach game thread for Fabric Loader: {error}"))?;
    let args = env
        .new_object_array(0, "java/lang/String", jni::objects::JObject::null())
        .map_err(|error| format!("Cannot create Fabric Loader arguments: {error}"))?;
    let args = jni::objects::JObject::from(args);
    let result = env.call_static_method(
        "net/fabricmc/loader/impl/launch/knot/KnotClient",
        "main",
        "([Ljava/lang/String;)V",
        &[jni::objects::JValue::Object(&args)],
    );
    if let Err(error) = result {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        return Err(format!("Fabric Loader initialization failed: {error}"));
    }
    Ok(())
}

static JVM: OnceLock<Mutex<Option<EmbeddedJvm>>> = OnceLock::new();

/// Start OpenJDK inside the current process and execute a real classfile as a runtime self-test.
/// The first call fixes the VM's classpath for the lifetime of the game process.
pub fn start_and_probe(
    runtime_home: &Path,
    native_library_dir: Option<&Path>,
    classpath: &[PathBuf],
) -> Result<i32, String> {
    let state = JVM.get_or_init(|| Mutex::new(None));
    let mut state = state
        .lock()
        .map_err(|_| "Embedded Java VM state is unavailable".to_owned())?;
    if state.is_none() {
        *state = Some(EmbeddedJvm::start(runtime_home, native_library_dir, classpath, &[])?);
    }
    Ok(state.as_ref().expect("VM was initialized").probe_value)
}

/// Start the embedded VM with the real Fabric runtime and invoke KnotClient. The GameProvider
/// initializes Fabric's mod discovery, Mixin transformer, class tweakers and entrypoint lifecycle.
pub fn start_and_launch_fabric(
    runtime_home: &Path,
    native_library_dir: Option<&Path>,
    classpath: &[PathBuf],
    game_dir: &Path,
    provider_jar: &Path,
    game_version: &str,
) -> Result<i32, String> {
    if !matches!(game_version, "26.3" | "1.21.1" | "1.20.1") {
        return Err(format!("Unsupported Fabric game profile: {game_version}"));
    }
    let properties = vec![
        format!("-Dmedian.fabric.gameDir={}", game_dir.display()),
        format!("-Dmedian.fabric.providerJar={}", provider_jar.display()),
        format!("-Dmedian.fabric.gameVersion={game_version}"),
        "-Dfabric.skipMcProvider=true".to_owned(),
        "-Dfabric.gameMappingNamespace=named".to_owned(),
        "-Dfabric.runtimeMappingNamespace=named".to_owned(),
        "-Dfabric.defaultModDistributionNamespace=named".to_owned(),
        "-Dfabric.side=client".to_owned(),
    ];
    let state = JVM.get_or_init(|| Mutex::new(None));
    let mut state = state
        .lock()
        .map_err(|_| "Embedded Java VM state is unavailable".to_owned())?;
    if state.is_none() {
        *state = Some(EmbeddedJvm::start(
            runtime_home,
            native_library_dir,
            classpath,
            &properties,
        )?);
    }
    let embedded = state.as_mut().expect("VM was initialized");
    if embedded.fabric_started {
        return Ok(embedded.probe_value);
    }
    if let Err(error) = execute_fabric_loader(&embedded.vm) {
        return Err(error);
    }
    embedded.fabric_started = true;
    Ok(embedded.probe_value)
}


/// Invoke Fabric mod entrypoints once the Rust game engine has finished constructing.
pub fn initialize_fabric_mods() -> Result<(), String> {
    let Some(state) = JVM.get() else {
        return Ok(());
    };
    let mut state = state
        .lock()
        .map_err(|_| "Embedded Java VM state is unavailable".to_owned())?;
    let Some(embedded) = state.as_mut() else {
        return Ok(());
    };
    if !embedded.fabric_started || embedded.fabric_mods_initialized {
        return Ok(());
    }

    let mut env = embedded
        .vm
        .attach_current_thread()
        .map_err(|error| format!("Cannot attach game thread for Fabric mod initialization: {error}"))?;
    let result = env.call_static_method(
        "io/github/medianwwe1/mediansedge/fabric/MedianFabricGameProvider",
        "initializeMods",
        "()V",
        &[],
    );
    embedded.fabric_mods_initialized = true;
    if let Err(error) = result {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        embedded.fabric_tick_failed = true;
        return Err(format!("Fabric mod entrypoint initialization failed: {error}; further callbacks disabled"));
    }
    Ok(())
}

/// Dispatch Fabric API client tick events into the class loader initialized by Knot.
pub fn fire_client_tick(start: bool, paused: bool) -> Result<(), String> {
    let Some(state) = JVM.get() else {
        return Ok(());
    };
    let mut state = state
        .lock()
        .map_err(|_| "Embedded Java VM state is unavailable".to_owned())?;
    let Some(embedded) = state.as_mut() else {
        return Ok(());
    };
    if !embedded.fabric_started || embedded.fabric_tick_failed {
        return Ok(());
    }

    let mut env = embedded
        .vm
        .attach_current_thread()
        .map_err(|error| format!("Cannot attach game tick thread to Fabric: {error}"))?;
    let method = if start { "fireClientTickStart" } else { "fireClientTickEnd" };
    let result = if start {
        env.call_static_method(
            "io/github/medianwwe1/mediansedge/fabric/MedianFabricGameProvider",
            method,
            "(Z)V",
            &[jni::objects::JValue::Bool(paused as jni::sys::jboolean)],
        )
    } else {
        env.call_static_method(
            "io/github/medianwwe1/mediansedge/fabric/MedianFabricGameProvider",
            method,
            "()V",
            &[],
        )
    };
    if let Err(error) = result {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        embedded.fabric_tick_failed = true;
        return Err(format!("Fabric API client tick callback failed: {error}; further callbacks disabled"));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn embedded_vm_executes_java_bytecode_in_the_test_process() {
        let home = std::env::var_os("JAVA_HOME")
            .map(PathBuf::from)
            .expect("CI must provide JAVA_HOME for the embedded JVM test");
        let result = start_and_probe(&home, None, &[]).unwrap();
        assert_eq!(result, 42);
    }
}
