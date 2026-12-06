//! Engine-independent storage and registration machinery shared by the game and mod API.

pub mod attachments;
pub mod byte_channel;
/// A level's capability generations, which kept capabilities compare (#3446).
pub mod capability_generations;
/// Authoritative list of engine-owned `sunrise:` custom-payload channels.
pub mod engine_channels;
/// Versioned, bounded protocol between Java mods and the Rust game.
pub mod java_bridge;
/// Validated custom mob definitions and deterministic, engine-neutral AI goal evaluation.
pub mod entity_ai;
/// Validated custom entity geometry, skeletal animation, particles and sound event definitions.
pub mod entity_visual_runtime;
/// In-process OpenJDK host and real Java bytecode execution probe (Android and Linux).
#[cfg(any(target_os = "android", target_os = "linux"))]
pub mod java_runtime;
/// Load-owned registry names and numeric slots, without game or API key types.
pub mod registry_keys;

pub mod block_definitions;
/// Validated Java blocks, items, behaviors, recipes and deterministic loot evaluation.
pub mod content_runtime;
/// Validated Java biome, dimension, generator, structure and ore definitions.
pub mod worldgen_runtime;
pub mod block_entities;
/// Immutable hook subscription bitsets, resolved once at installation.
pub mod subscribers;
/// Session-only watered-area indexes, shared by server gameplay and the mod disable boundary.
pub mod water_tickets;
