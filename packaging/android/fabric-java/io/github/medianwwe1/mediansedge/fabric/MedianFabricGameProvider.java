package io.github.medianwwe1.mediansedge.fabric;

import java.io.ByteArrayInputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.EnumSet;
import java.util.List;
import java.util.Set;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.api.ModInitializer;
import net.fabricmc.loader.api.ModContainer;
import net.fabricmc.loader.impl.FabricLoaderImpl;
import net.fabricmc.loader.impl.game.GameProvider;
import net.fabricmc.loader.impl.game.patch.GameTransformer;
import net.fabricmc.loader.impl.launch.FabricLauncher;
import net.fabricmc.loader.impl.metadata.DependencyOverrides;
import net.fabricmc.loader.impl.metadata.LoaderModMetadata;
import net.fabricmc.loader.impl.metadata.ModMetadataParser;
import net.fabricmc.loader.impl.metadata.VersionOverrides;
import net.fabricmc.loader.impl.util.Arguments;
import net.fabricmc.loader.impl.util.SystemProperties;

public final class MedianFabricGameProvider implements GameProvider {
    private static final String GAME_VERSION = resolveGameVersion();

    private static String resolveGameVersion() {
        String configured = System.getProperty("median.fabric.gameVersion", "26.3").trim();
        if (!configured.equals("26.3") && !configured.equals("1.21.1") && !configured.equals("1.20.1")) {
            throw new IllegalArgumentException(
                    "Unsupported Median's Edge Fabric game profile " + configured
                            + "; supported profile targets are 26.3, 1.21.1 and 1.20.1");
        }
        return configured;
    }
    private static volatile ClassLoader fabricClassLoader;
    private static volatile boolean modsInitialized;
    private Path gameDirectory;
    private Path providerJar;
    private Arguments arguments = new Arguments();

    @Override
    public String getGameId() {
        return "minecraft-rust";
    }

    @Override
    public String getGameName() {
        return "Minecraft Rust (Median's Edge)";
    }

    @Override
    public String getRawGameVersion() {
        return GAME_VERSION;
    }

    @Override
    public String getNormalizedGameVersion() {
        return GAME_VERSION;
    }

    @Override
    public Collection<BuiltinMod> getBuiltinMods() {
        if (providerJar == null) {
            throw new IllegalStateException("Median's Edge provider was not initialized");
        }
        List<BuiltinMod> mods = new ArrayList<>();
        mods.add(builtin("minecraft", GAME_VERSION, null));
        return Collections.unmodifiableList(mods);
    }

    private BuiltinMod builtin(String id, String version, String provides) {
        String json = "{\"schemaVersion\":1,\"id\":\"" + id + "\",\"version\":\"" + version
                + "\",\"environment\":\"*\""
                + (provides == null ? "" : ",\"provides\":[\"" + provides + "\"]")
                + (id.equals("fabric-api-base") ? ",\"depends\":{\"fabricloader\":\">=0.19.3\"}"
                    : id.equals("fabric-lifecycle-events-v1") ? ",\"depends\":{\"fabricloader\":\">=0.19.3\",\"fabric-api-base\":\">=2.1.1\"}"
                    : id.equals("fabric-api") ? ",\"depends\":{\"fabricloader\":\">=0.19.3\",\"fabric-api-base\":\">=2.1.1\",\"fabric-lifecycle-events-v1\":\"*\"}" : "")
                + "}";
        try {
            LoaderModMetadata metadata = ModMetadataParser.parseMetadata(
                    new ByteArrayInputStream(json.getBytes(StandardCharsets.UTF_8)),
                    providerJar.toString(),
                    Collections.<String>emptyList(),
                    new VersionOverrides(),
                    new DependencyOverrides(gameDirectory.resolve("config")),
                    false
            );
            return new BuiltinMod(Collections.singletonList(providerJar), metadata);
        } catch (Exception error) {
            throw new IllegalStateException("Could not create built-in " + id + " mod metadata", error);
        }
    }

    @Override
    public String getEntrypoint() {
        return "io.github.medianwwe1.mediansedge.fabric.MedianFabricGameProvider";
    }

    @Override
    public Path getLaunchDirectory() {
        return gameDirectory;
    }

    @Override
    public boolean requiresUrlClassLoader() {
        return false;
    }

    @Override
    public Set<BuiltinTransform> getBuiltinTransforms(String className) {
        return EnumSet.of(BuiltinTransform.CLASS_TWEAKS);
    }

    @Override
    public boolean isEnabled() {
        return true;
    }

    @Override
    public boolean hasAwtSupport() {
        return false;
    }

    @Override
    public boolean canOpenErrorGui() {
        return false;
    }

    @Override
    public boolean locateGame(FabricLauncher launcher, String[] args) {
        arguments = new Arguments();
        arguments.parse(args);
        String gamePath = System.getProperty("median.fabric.gameDir");
        String bridgePath = System.getProperty("median.fabric.providerJar");
        if (gamePath == null || bridgePath == null) return false;
        gameDirectory = Paths.get(gamePath).toAbsolutePath().normalize();
        providerJar = Paths.get(bridgePath).toAbsolutePath().normalize();
        System.setProperty(SystemProperties.GAME_MAPPING_NAMESPACE, "named");
        System.setProperty(SystemProperties.RUNTIME_MAPPING_NAMESPACE, "named");
        System.setProperty(SystemProperties.DEFAULT_MOD_DISTRIBUTION_NAMESPACE, "named");
        return Files.isDirectory(gameDirectory) && Files.isRegularFile(providerJar);
    }

    @Override
    public void initialize(FabricLauncher launcher) {
        try {
            Path modrinthMods = gameDirectory.resolve("mods");
            Path importedMods = gameDirectory.resolve("java-mods");
            Path modDirectory = Files.isDirectory(modrinthMods) ? modrinthMods : importedMods;
            Files.createDirectories(modDirectory);
            Files.createDirectories(gameDirectory.resolve("config"));
            System.setProperty("fabric.modsFolder", modDirectory.toString());
        } catch (Exception error) {
            throw new IllegalStateException("Could not prepare the Fabric profile directories", error);
        }
        System.setProperty(SystemProperties.GAME_VERSION, GAME_VERSION);
        launcher.addToClassPath(providerJar);
    }

    @Override
    public GameTransformer getEntrypointTransformer() {
        // Median's Edge is not a Java Minecraft jar. Fabric still needs a transformer instance,
        // but there are no vanilla game patches to locate. The default transformer leaves its
        // patchedClasses map uninitialized until locateEntrypoints() runs, so Knot later crashes
        // when it asks the transformer about a class. Returning null here is the documented
        // GameProvider contract for non-Minecraft host applications; Mixin and class tweakers
        // remain installed by Knot's normal transformation pipeline.
        return new GameTransformer() {
            @Override
            public byte[] transform(String className) {
                return null;
            }
        };
    }

    @Override
    public void unlockClassPath(FabricLauncher launcher) {
    }

    public static void fireClientTickStart() {
        fireClientTickStart(false);
    }

    public static void fireClientTickStart(boolean paused) {
        invokeClientTick("fireStart", paused);
    }

    public static void fireClientTickEnd() {
        invokeClientTick("fireEnd");
    }

    private static Class<?> clientTickEventsClass() {
        ClassLoader loader = Thread.currentThread().getContextClassLoader();
        if (loader == null) loader = fabricClassLoader;
        if (loader == null) loader = MedianFabricGameProvider.class.getClassLoader();
        try {
            return Class.forName(
                    "net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents", true, loader);
        } catch (ClassNotFoundException error) {
            throw new IllegalStateException(
                    "Fabric client tick events are missing from the active Knot classloader "
                            + loader + "; context=" + Thread.currentThread().getContextClassLoader()
                            + "; provider=" + MedianFabricGameProvider.class.getClassLoader(),
                    error);
        }
    }

    private static void invokeClientTick(String method) {
        try {
            clientTickEventsClass().getMethod(method).invoke(null);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException("Fabric client tick event dispatch failed for " + method, error);
        }
    }

    private static void invokeClientTick(String method, boolean paused) {
        try {
            clientTickEventsClass().getMethod(method, boolean.class).invoke(null, paused);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException("Fabric client tick event dispatch failed for " + method, error);
        }
    }

    @Override
    public void launch(ClassLoader loader) {
        fabricClassLoader = loader;
        Thread.currentThread().setContextClassLoader(loader);
        FabricLoaderImpl.INSTANCE.prepareModInit(gameDirectory, null);
        System.out.println("Median's Edge Fabric Loader prepared; mod entrypoints are deferred until the Rust game engine is ready.");
    }

    public static synchronized void initializeMods() {
        if (modsInitialized) return;
        if (fabricClassLoader == null) {
            throw new IllegalStateException("Fabric Loader has not prepared its mod classloader");
        }
        Thread.currentThread().setContextClassLoader(fabricClassLoader);
        FabricLoaderImpl fabric = FabricLoaderImpl.INSTANCE;
        fabric.invokeEntrypoints("main", ModInitializer.class, ModInitializer::onInitialize);
        fabric.invokeEntrypoints("client", ClientModInitializer.class, ClientModInitializer::onInitializeClient);
        StringBuilder loaded = new StringBuilder();
        for (ModContainer mod : fabric.getAllMods()) {
            if (loaded.length() > 0) loaded.append(", ");
            loaded.append(mod.getMetadata().getId());
        }
        modsInitialized = true;
        System.out.println("Median's Edge Fabric Loader initialized " + fabric.getAllMods().size()
                + " mod(s): " + loaded);
        System.out.println("Median's Edge Fabric API compatibility: base event API enabled; game-dependent modules remain unavailable until their Rust bridges exist.");
    }

    @Override
    public Arguments getArguments() {
        return arguments;
    }

    @Override
    public String[] getLaunchArguments(boolean sanitize) {
        return arguments.toArray();
    }

    @Override
    public String getRuntimeNamespace(String defaultNamespace) {
        return "named";
    }

    @Override
    public String getDefaultModDistributionNamespace(String defaultNamespace) {
        return "named";
    }
}
