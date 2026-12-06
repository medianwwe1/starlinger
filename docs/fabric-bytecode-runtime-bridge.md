# Median's Edge: Fabric bytecode bridge for the Rust game

## Product requirement

Keep the Rust game engine as the only world simulation and renderer while allowing imported Java Fabric mods to execute their mod logic against a compatibility API implemented by Median's Edge. Do not start or embed the Java Minecraft client. Do not silently convert a JAR into a native package and describe that as Java compatibility.

This is a long-running compatibility project, not a one-commit feature. An imported JAR is not considered supported until its code has executed and its advertised feature has passed an in-game test on the Rust engine.

## Non-negotiable architecture

- Rust remains authoritative: world state, registries, entities, block entities, ticks, networking, rendering, audio, input, saves and world generation remain owned by the Rust game.
- Java is a mod execution environment only. The bridge loads mod bytecode and calls mod entrypoints; it must not launch Mojang's Java game client or replace the Rust engine.
- Fabric is an API contract to emulate. Fabric Loader lifecycle, metadata, entrypoints, dependency resolution, events, registries, networking and supported mixin transformations need explicit implementations or adapters.
- A compatibility facade maps Java calls to Rust capabilities. Java-facing Minecraft/Fabric classes are API shims whose methods cross a narrow JNI/FFI boundary into Rust. Calls must be safe on the correct game thread.
- Unknown classes, methods, mixins, access wideners, dependencies, bytecode versions and unsupported APIs must be reported before enabling a profile. Never drop them silently.
- .medimod remains the native package format. Original .jar files remain intact in a Java-mod profile; they are not renamed to .medimod. A future .medimod may bundle a bridge port, metadata, assets and original-source references, but it must not disguise unexecuted Java code as a native mod.

## Runtime investigation gate

Before selecting the execution backend, prototype and benchmark on Android arm64:
1. Verify whether Android ART can load D8-transformed mod bytecode through a dedicated class loader with the required Java language/library surface.
2. Test a Fabric Loader-compatible lifecycle prototype without the Minecraft client.
3. Identify required JVM APIs, invokedynamic/bootstrap methods, reflection, Unsafe, class transformation and Mixin requirements that ART cannot provide or that need a separate JVM.
4. Compare an ART/Dex path with an embedded OpenJDK-compatible runtime. Choose only after a real mod entrypoint and callback execute on-device.
5. Confirm compatibility with the Android NativeActivity, thread model, linker, ABI, app packaging and licensing constraints.

A JVM alone does not solve compatibility. It executes bytecode; the Minecraft and Fabric classes called by that bytecode still need to exist and behave correctly.

## Layered implementation

### A. Import and profile model
- Keep original JAR bytes and SHA-256 in a profile-specific java-mods directory.
- Parse fabric.mod.json, nested JARs, entrypoints, environment, dependencies, access wideners, mixin configs, language adapters and declared Minecraft/Fabric versions.
- Resolve exact game/API versions and dependency graphs before changing the profile.
- Import Modrinth .mrpack and supported CurseForge/Prism exports into isolated profiles; preserve configs, overrides, resource packs, shader packs and all mod files.
- Provide an import report with explicit blockers and a per-mod support state.

### B. Java execution host
- Implement deterministic start, stop, reload and crash handling.
- Load mod classes in isolated profile class loaders; enforce dependency order and client/common separation.
- Expose only versioned bridge interfaces across JNI. Keep callbacks, object handles and ownership rules explicit.
- Marshal game mutations onto the Rust game thread; prohibit arbitrary background-thread mutation.
- Keep Java exceptions and stack traces in the game's diagnostic log.

### C. Fabric/Minecraft compatibility facade
Implement by versioned API modules rather than one giant unversioned shim:
- Fabric Loader metadata, entrypoints, lifecycle and environment APIs.
- Event bus and callback registration.
- Registries for blocks, items, entities, block entities, fluids, effects, particles, sounds, recipes and attributes.
- World, level, chunk, block-state, item-stack, entity and player views backed by Rust handles.
- Tick scheduling, commands, permissions and game rules.
- Networking packet registration and serialization.
- Resource reload, assets, localization, models, textures, animation and sound.
- Rendering hooks, camera, HUD and renderer registration mapped to the Rust renderer.
- Data loading, tags, loot, recipes, structures, biomes and world-generation hooks.
- Access wideners and Mixin support only where transformations can be safely applied to the compatibility facade; arbitrary transformation of the Rust engine is not implied.

### D. Rust adapters
- Each facade API maps to a documented Rust capability and has a versioned contract.
- Registrations are staged and validated before activation.
- Runtime callbacks are budgeted and isolated; errors disable the offending mod callback/profile rather than corrupting world state.
- Save data and network identifiers are namespaced by mod ID.
- Client-only APIs cannot run on server/headless contexts.

### E. Compatibility reporting
Use distinct states:
- Metadata valid: archive and manifest parsed.
- Dependencies resolved: required dependencies and versions available.
- Bytecode loadable: runtime loaded all required classes.
- Entrypoints executed: Fabric lifecycle completed.
- API coverage complete: all required API calls/mixins are implemented.
- Feature tested: the mod's declared feature was exercised in the Rust game.
- Blocked/unsupported: include exact missing classes, methods, mixins or capabilities.

Only the final tested state may be described as gameplay-compatible.

## First vertical slice

Build one complete, testable path before claiming broad support:
1. Profile import preserves a simple Java Fabric JAR and its metadata.
2. The selected execution backend loads its class and invokes a real Fabric entrypoint.
3. A Java mod registers one custom item through the compatibility facade.
4. The Rust registry creates the item, exposes it to inventory and persists it in a save.
5. A test verifies item registration, use, save/reload and clean shutdown on Android arm64.

Then expand to blocks and block entities, events/ticks, entities and AI, world generation, networking, rendering/camera, dimensions and modpacks. Each feature needs a Java fixture mod and an automated Rust-side test.

## Test matrix and acceptance criteria

Maintain real fixture JARs for an entrypoint-only/library mod, custom item with use callback, custom block with state and block entity, custom entity with attributes and AI, biome/ore/structure/world-generation mod, client camera/HUD/renderer mod, networking mod, dimension mod, Mixin-heavy mod and multi-mod dependency pack.

For each fixture record manifest parse, dependency resolution, class loading, entrypoint execution, callbacks, feature behavior, save/reload, performance cost, crash/log output and unsupported API list. Test on Android arm64 and desktop CI. A green APK build is not evidence of mod compatibility.

## Performance and safety constraints

- Keep hot world simulation and rendering in Rust; cross the language boundary for registration and mod callbacks, not per-pixel or per-vertex work.
- Batch read-only snapshots and mutations where possible.
- Put explicit budgets on callbacks and allocations; expose per-mod CPU/memory diagnostics.
- Validate archive paths, cap decompressed sizes, verify hashes and reject malformed manifests.
- Never execute imported code during archive inspection. Ask for confirmation before enabling a mod profile.

## Current repository status

The existing sunrise-port-pack pipeline inspects Java class files and carries over selected data/assets. Android Fabric JAR imports preserve the original JAR bytes in the game's java-mods/ folder and now validate and retain the original fabric.mod.json beside each JAR. The new sunrise-mod-package::fabric reader extracts mod identity, entrypoints, dependency declarations, nested JAR paths, mixin declarations and access-widener metadata without executing classes. Its resolver orders required mods and reports missing required/optional dependencies, conflicts, duplicate IDs and cycles, and evaluates semver-style ranges against installed mod versions and supplied Minecraft/loader versions. Declared nested JAR libraries are extracted with path, count and size limits. Mixin configuration JSON and access-widener v1/v2 declarations are parsed and validated at import, including client/common/server mixin lists and transitive v2 rules; these transformations are not applied to bytecode. A bounded static class census also identifies likely custom blocks/items, entities, renderers, worldgen, networking, events and other Java feature categories from superclass/method references, without executing classes.

The new sunrise-mod-package::mrpack reader validates Modrinth format-1 manifests, HTTPS download references, hashes, safe relative paths, symlink-free archive entries and bounded override sizes. Android imports download client files through the launcher's proxy-aware, streaming checksum verifier, apply overrides into a separate java-modpacks/<versionId>/ profile, preserve the manifest, and replace an existing profile through a staged directory. The Android startup hook now reads the selected profile manifest, chooses its Minecraft version, runs dependency preflight, and launches the embedded Fabric runtime against that profile. The APK currently bundles Fabric Loader 0.20.1 and its pinned transformation libraries; the exact Fabric Loader version declared by a pack is not dynamically installed or selected yet.

The repository now contains an embedded OpenJDK JNI host, a Fabric Knot/GameProvider bootstrap, a Java-to-Rust command bridge contract, and a host-side Fabric Loader smoke test covering entrypoint invocation, Mixin, access wideners, event dispatch and tick callbacks. The Android game startup hook now invokes the embedded host for the selected Java-mod profile. Host smoke tests prove loader entrypoint, Mixin, access-widener and event execution; an Android arm64 build and on-device session are still required to verify the integrated lifecycle. Arbitrary game-dependent Fabric APIs and version-specific mappings remain incomplete, so no modpack can yet be called playable.

The current profile bootstrap recognizes Minecraft 26.3, 1.21.1 and 1.20.1. The Android launch path now reads the Minecraft version from the selected Modrinth profile manifest, validates it against the supported profile set, and passes it through to the embedded JVM GameProvider. Direct JAR-only profiles without a Modrinth manifest retain the 26.3 default. The Fabric GameProvider reports the selected profile version to Fabric Loader rather than always advertising 26.3. The host smoke matrix exercises the same loader fixture against all three version labels and selects the corresponding Mixin Java compatibility level (Java 25, 21 or 17). This is version selection and loader bootstrapping only: it does not make game classes binary-compatible across versions, supply missing Minecraft APIs, or imply that any modpack is gameplay-compatible.

### Requested modpack targets

| Target | Minecraft | Compatibility focus |
|---|---:|---|
| Fabulously Optimized | 26.3 | Fabric client stack, Sodium-style renderer integration, Iris/shader path, resource packs, entity/block rendering and client settings |
| Better MC [FABRIC] BMC3 | 1.21.1 | Full content stack: dependencies, registries, entities/AI, blocks/items, world generation, structures, dimensions, recipes and gameplay |
| Better MC [FABRIC] BMC2 | 1.20.1 | Separate legacy API/mapping profile and the same content/gameplay coverage, including Java 17-era mods |

Modpack manifests must determine the exact mod and dependency versions for each release. Do not mix JARs between the three game profiles. A profile is only considered supported after its complete dependency set passes loader, API coverage and in-game feature tests on the Rust engine.

## Delivery rule

Do not publish an APK as the requested Java-mod-compatible release until the first vertical slice passes on a real Android arm64 device. Subsequent releases must publish the fixture test report and state exactly which API families are supported.
