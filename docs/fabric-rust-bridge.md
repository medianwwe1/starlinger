# Fabric-to-Rust compatibility bridge

## Goal

Let a player import a Fabric 1.21.1 mod JAR into a Rust-native game instance without installing a Java runtime or executing Java bytecode. The bridge translates supported mod data and explicitly reimplements supported behaviours against the Rust mod API.

This is a porting bridge, not a JVM, Java launcher, or promise that arbitrary Fabric bytecode can run unchanged.

## Pipeline

1. **Identify** — read `fabric.mod.json`, Minecraft/Fabric version constraints, entrypoints, mixin declarations, access wideners, nested jars, dependencies, license and declared environment.
2. **Resolve** — select only dependencies available for the target Rust game build. Report missing, incompatible and client/server-only dependencies before changing the instance.
3. **Carry data** — reuse `sunrise-port-pack` to convert compatible assets, recipes, loot, tags, structures and world-generation data.
4. **Map API usage** — inspect class-file metadata and bytecode references without loading the JAR. Map a deliberately bounded set of Fabric API calls to Rust API capabilities. Unknown calls are reported, never silently ignored.
5. **Generate Rust port** — emit a local port project/package with a manifest recording the original mod, version, license, source hash, supported features and omitted features. Behaviour is implemented as Rust-native hooks; no Java class files are shipped for execution.
6. **Validate** — run schema checks, dependency checks and deterministic headless tests. Compare observable behaviour against documented mod behaviour or permitted reference fixtures.
7. **Install** — show a compatibility report and require confirmation before enabling the generated Rust-native package.

## Compatibility tiers

- **Data** — resources and data-driven content only.
- **Mapped behaviour** — supported, recognized Fabric API patterns translated to Rust hooks.
- **Manual port required** — Java logic, custom registries, entities, block entities, networking or rendering that has no equivalent mapping.
- **Unsupported** — Mixins/access wideners or arbitrary JVM-dependent behaviour for which no safe Rust implementation exists.

A mod is not marked compatible merely because its JAR parses or its metadata is valid.

## First Fabric API surface

Implement and test the bridge incrementally, starting with:
- `fabric.mod.json` parsing and version/dependency validation;
- common/client environment separation;
- resource and data carry-over for 1.21.1;
- block/item registration patterns;
- recipes, tags, loot and supported world-generation formats;
- simple item-use, block-use, placement, break and tick behaviours where the bytecode/API pattern can be mapped unambiguously.

Do not claim support yet for arbitrary Mixins, custom entity AI, custom renderers, arbitrary networking, or mods that require a Java library at runtime.

## Required test matrix

Use real, locally supplied Fabric 1.21.1 JARs and keep each result separate:
- data-only mod;
- simple item/block behaviour mod;
- world-generation/structure mod;
- custom mob/entity mod;
- camera/client animation mod;
- library/dependency mod;
- Mixin-heavy mod.

For each, record: metadata parsed, dependencies resolved, data carried, behaviour mapped, game launch, feature-level test, crash/log result, and omitted features. A successful import is not a successful gameplay test.

## Version policy

The source mod's Minecraft version and the Rust target version are distinct. Fabric 1.21.1 data must pass explicit conversion and validation for the selected Rust game build. Never assume that a 1.21.1 JAR is directly compatible with Rust 1.26.1 or 1.26.2. The launcher must show the tested target version and bridge result per mod.

## Non-goals

- Bundling a Java/JRE/JDK runtime.
- Launching a Fabric Loader inside the Rust game.
- Claiming universal support for all Fabric mods.
- Silently dropping unknown APIs, dependencies or required features.
