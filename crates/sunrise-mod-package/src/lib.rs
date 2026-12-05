//! Sunrise's mod files (`docs/modding/src/how-to/content-mods.md`): content mods (`.smod`: blocks, items, data and
//! assets, no code), modpacks and, with `index`, the mod registry's index. Code mods are
//! native (docs/modding/src/how-to/native-mods.md).
#[cfg(feature = "index")]
mod checkout;
pub mod content;
pub mod dependencies;
pub mod durable;
pub mod enabled;
/// Fabric metadata inspection for Java-mod preflight; this does not execute bytecode.
pub mod fabric;
/// Fabric Mixin configuration and access-widener preflight parsing.
pub mod fabric_transform;
/// Validation of Mixin and access-widener resources before Java guest startup.
pub mod fabric_preflight;
pub mod extension_tags;
pub mod game_identity;
#[cfg(all(
    feature = "runtime-process",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod holder;
// Starling: Horizon's packages, made Sunrise's as they are installed.
pub mod horizon;
pub mod icon;
#[cfg(feature = "index-read")]
pub mod index;
pub mod install_lock;
pub mod internals;
/// Deterministic Fabric classpath and entrypoint plan for the future Java guest.
pub mod java_classpath;
pub mod library_identity;
#[cfg(all(
    feature = "runtime-process",
    any(target_os = "linux", target_os = "macos", windows)
))]
pub mod local_control;
#[cfg(feature = "runtime-process")]
pub mod locks;
pub mod manifest;
pub mod mixins_tool;
pub mod mod_list;
pub mod modpack;
/// Modrinth .mrpack manifest and archive validation.
pub mod mrpack;
pub mod native_route;
#[cfg(feature = "runtime-process")]
pub mod output;
pub mod packages;
#[cfg(feature = "index")]
pub mod page;
pub mod runtime;
#[cfg(feature = "runtime-process")]
pub mod runtime_leases;
#[cfg(feature = "sdk")]
pub mod sdk;
pub mod selection;

pub use content::Content;
pub use manifest::{Capability, Manifest, Package, find};
/// A build's surface (`surface.json`) and a mod's uses table: the SDK's records the fit test
/// compares.
#[cfg(feature = "prebuilt")]
pub use mod_surface;
/// The SDK's build-pinned data files and their common header.
pub use mod_surface::build_data;
