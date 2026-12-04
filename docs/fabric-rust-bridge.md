# Fabric-to-Rust compatibility bridge

> Status: The original data-porting design below is not the requested Java-mod runtime. Median's Edge now targets the Rust-native bytecode bridge specified in fabric-bytecode-runtime-bridge.md.

## What this document used to describe

The earlier approach parsed Fabric JAR metadata and class-file references, carried over compatible assets/data, and generated Rust-native content. It did not execute Java bytecode. It could not provide arbitrary Java mod behavior, custom Java AI, custom renderers, or general Fabric Loader compatibility.

That data-porting pipeline remains useful as an optional fallback for compatible data-driven content, but it must never be presented as equivalent to running a Java Fabric mod.

## Required behavior going forward

- Keep the Rust game as the engine and source of truth.
- Execute Java mod entrypoints through a dedicated mod runtime hosted by Median's Edge.
- Implement the Minecraft/Fabric API surface as explicit adapters into Rust systems.
- Preserve original JARs and modpack metadata in isolated profiles.
- Keep .medimod for native packages; do not rename arbitrary JARs into native packages.
- Report unsupported APIs and dependencies honestly.

See fabric-bytecode-runtime-bridge.md for the execution-backend investigation, API layers, first vertical slice, test matrix and release acceptance criteria.
