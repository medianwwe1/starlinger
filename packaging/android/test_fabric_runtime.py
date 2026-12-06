#!/usr/bin/env python3
"""Host smoke test for Median's Edge's embedded Fabric Loader integration."""

import json
import os
import subprocess
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUNTIME = ROOT / "target" / "android" / "fabric-runtime"
GAME_VERSION = os.environ.get("MEDIAN_FABRIC_GAME_VERSION", "26.3")
JARS = [
    "fabric-loader.jar",
    "median-edge-fabric-provider.jar",
    "asm-9.10.1.jar",
    "asm-analysis-9.10.1.jar",
    "asm-commons-9.10.1.jar",
    "asm-tree-9.10.1.jar",
    "asm-util-9.10.1.jar",
    "sponge-mixin-0.17.5+mixin.0.8.7.jar",
]


def main():
    missing = [name for name in JARS if not (RUNTIME / name).is_file()]
    if missing:
        raise SystemExit("Fabric runtime is incomplete: " + ", ".join(missing))

    java_home = Path(os.environ.get("JAVA_HOME", ""))
    java = java_home / "bin" / "java"
    javac = java_home / "bin" / "javac"
    if not java.is_file() or not javac.is_file():
        raise SystemExit("JAVA_HOME must provide java and javac")

    classpath = os.pathsep.join(str(RUNTIME / name) for name in JARS)
    with tempfile.TemporaryDirectory(prefix="median-fabric-smoke-") as temporary:
        root = Path(temporary)
        source = root / "src"
        classes = root / "classes"
        launcher_classes = root / "launcher-classes"
        game = root / "game"
        profile = game / "java-modpacks" / "smoke-profile"
        mods = profile / "mods"
        for folder in (source / "test/mod", source / "test/mixin", classes, launcher_classes, mods):
            folder.mkdir(parents=True, exist_ok=True)

        (source / "test/mod/LoaderSmokeMod.java").write_text(
            """package test.mod;
import java.lang.reflect.Modifier;
import java.nio.file.Paths;
import java.util.concurrent.atomic.AtomicInteger;
import net.fabricmc.api.ModInitializer;
import net.fabricmc.fabric.api.event.Event;
import net.fabricmc.fabric.api.event.EventFactory;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import io.github.medianwwe1.mediansedge.fabric.FabricApiTestTarget;
import io.github.medianwwe1.mediansedge.fabric.MedianFabricGameProvider;
import net.minecraft.resources.Identifier;
import io.github.juanluci.starling.JavaModBridge;
public final class LoaderSmokeMod implements ModInitializer {
    public interface PhaseListener { void call(); }
    public interface DecisionListener { boolean allow(); }
    public interface UntilListener { String call(); }
    public interface ChainListener { int apply(int value, int increment); }
    public void onInitialize() {
        if (!System.getProperty("median.fabric.gameVersion").equals(
                new MedianFabricGameProvider().getRawGameVersion()))
            throw new AssertionError("Fabric GameProvider did not expose the selected Minecraft profile version");
        if (!JavaModBridge.class.getName().equals("io.github.juanluci.starling.JavaModBridge"))
            throw new AssertionError("Java-to-Rust bridge class is missing from the embedded runtime");
        try {
            JavaModBridge.class.getDeclaredMethod("nativeCommand", String.class, String.class);
            JavaModBridge.class.getDeclaredMethod("nativePollEvent", String.class);
        } catch (ReflectiveOperationException error) {
            throw new AssertionError("Java-to-Rust JNI bridge methods are missing", error);
        }
        if (FabricApiTestTarget.value() != 42) throw new AssertionError("Mixin transformation did not run");
        if (!Paths.get(System.getProperty("fabric.modsFolder")).equals(
                Paths.get(System.getProperty("median.fabric.gameDir")).resolve("mods")))
            throw new AssertionError("Fabric Loader did not use the selected profile's isolated mods folder");
        try {
            if (!Modifier.isPublic(FabricApiTestTarget.class.getDeclaredMethod("hidden").getModifiers()))
                throw new AssertionError("Access Widener was not applied");
        } catch (ReflectiveOperationException error) {
            throw new AssertionError(error);
        }
        AtomicInteger calls = new AtomicInteger();
        Event<Runnable> event = EventFactory.createArrayBacked(Runnable.class,
            listeners -> () -> { for (Runnable listener : listeners) listener.run(); });
        event.register(calls::incrementAndGet);
        event.register(calls::incrementAndGet);
        event.invoker().run();
        if (calls.get() != 2) throw new AssertionError("Fabric API event dispatch failed");
        AtomicInteger ticks = new AtomicInteger();
        ClientTickEvents.START_CLIENT_TICK.register(client -> ticks.incrementAndGet());
        ClientTickEvents.END_CLIENT_TICK.register(client -> ticks.incrementAndGet());
        MedianFabricGameProvider.fireClientTickStart();
        MedianFabricGameProvider.fireClientTickEnd();
        if (ticks.get() != 2) throw new AssertionError("Fabric client tick event bridge failed");

        java.util.List<String> order = new java.util.ArrayList<>();
        Event<PhaseListener> phased = EventFactory.createWithPhases(PhaseListener.class,
            listeners -> () -> { for (PhaseListener listener : listeners) listener.call(); },
            Identifier.fromNamespaceAndPath("median", "early"), Event.DEFAULT_PHASE);
        phased.register(Event.DEFAULT_PHASE, () -> order.add("default"));
        phased.register(Identifier.fromNamespaceAndPath("median", "early"), () -> order.add("early"));
        phased.invoker().call();
        if (!order.equals(java.util.Arrays.asList("early", "default")))
            throw new AssertionError("Fabric event phase ordering failed: " + order);

        Event<DecisionListener> decisions = EventFactory.create(DecisionListener.class,
            EventFactory.Behavior.STOP_ON_FALSE);
        AtomicInteger decisionCalls = new AtomicInteger();
        decisions.register(() -> { decisionCalls.incrementAndGet(); return true; });
        decisions.register(() -> { decisionCalls.incrementAndGet(); return false; });
        decisions.register(() -> { decisionCalls.incrementAndGet(); return true; });
        if (decisions.invoker().allow() || decisionCalls.get() != 2)
            throw new AssertionError("Fabric STOP_ON_FALSE behavior failed");

        Event<UntilListener> until = EventFactory.createArrayBacked(UntilListener.class,
            EventFactory.invokerUntil(UntilListener.class, "PASS", EventFactory.ExceptionHandling.PROPAGATE));
        until.register(() -> "PASS");
        until.register(() -> "STOP");
        until.register(() -> "LATE");
        if (!"STOP".equals(until.invoker().call()))
            throw new AssertionError("Fabric invokerUntil behavior failed");

        Event<ChainListener> chain = EventFactory.create(ChainListener.class, EventFactory.Behavior.CHAIN);
        chain.register((value, increment) -> value + increment);
        chain.register((value, increment) -> value + increment * 2);
        if (chain.invoker().apply(3, 4) != 15)
            throw new AssertionError("Fabric CHAIN behavior failed");

        Event<Runnable> suppressed = EventFactory.create(Runnable.class,
            EventFactory.Behavior.INVOKE_ALL, EventFactory.ExceptionHandling.SUPPRESS);
        AtomicInteger afterFailure = new AtomicInteger();
        suppressed.register(() -> { throw new IllegalStateException("expected listener failure"); });
        suppressed.register(afterFailure::incrementAndGet);
        suppressed.invoker().run();
        if (afterFailure.get() != 1)
            throw new AssertionError("Fabric exception suppression did not continue dispatch");

        phased.addPhaseOrdering(Event.DEFAULT_PHASE, Identifier.fromNamespaceAndPath("median", "early"));
        order.clear();
        phased.invoker().call();
        if (order.size() != 2 || !order.contains("early") || !order.contains("default"))
            throw new AssertionError("Fabric event phase cycle handling broke dispatch");

        System.setProperty("median.fabric.smoke.initialized", "yes");
        System.out.println("MEDIAN_FABRIC_SMOKE_OK");
    }
}
""",
            encoding="utf-8",
        )
        (source / "test/mixin/TargetMixin.java").write_text(
            """package test.mixin;
import io.github.medianwwe1.mediansedge.fabric.FabricApiTestTarget;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
@Mixin(value = FabricApiTestTarget.class, remap = false)
public abstract class TargetMixin {
    @Inject(method = "value", at = @At("HEAD"), cancellable = true, remap = false)
    private static void median$replace(CallbackInfoReturnable<Integer> callback) {
        callback.setReturnValue(42);
    }
}
""",
            encoding="utf-8",
        )
        (source / "RuntimeSmokeLauncher.java").write_text(
            """import net.fabricmc.loader.impl.launch.knot.KnotClient;
import io.github.medianwwe1.mediansedge.fabric.MedianFabricGameProvider;
public final class RuntimeSmokeLauncher {
    public static void main(String[] args) {
        KnotClient.main(args);
        if (System.getProperty("median.fabric.smoke.initialized") != null)
            throw new AssertionError("Fabric entrypoints ran before the Rust engine-ready signal");
        MedianFabricGameProvider.initializeMods();
        if (!"yes".equals(System.getProperty("median.fabric.smoke.initialized")))
            throw new AssertionError("Fabric entrypoints did not run after the engine-ready signal");
    }
}
""",
            encoding="utf-8",
        )
        subprocess.run(
            [
                str(javac), "--release", "8", "-encoding", "UTF-8",
                "-classpath", classpath, "-d", str(classes),
                str(source / "test/mod/LoaderSmokeMod.java"),
                str(source / "test/mixin/TargetMixin.java"),
            ],
            check=True,
        )
        subprocess.run(
            [
                str(javac), "--release", "8", "-encoding", "UTF-8",
                "-classpath", classpath, "-d", str(launcher_classes),
                str(source / "RuntimeSmokeLauncher.java"),
            ],
            check=True,
        )
        launch_classpath = os.pathsep.join([str(launcher_classes), classpath])

        metadata = {
            "schemaVersion": 1,
            "id": "median-fabric-runtime-smoke",
            "version": "1.0.0",
            "environment": "client",
            "entrypoints": {"main": ["test.mod.LoaderSmokeMod"]},
            "mixins": ["median-fabric-smoke.mixins.json"],
            "accessWidener": "median-fabric-smoke.accesswidener",
            "depends": {
                "minecraft": GAME_VERSION,
                "fabricloader": ">=0.20.1",
            },
        }
        mixin_config = {
            "required": True,
            "minVersion": "0.8.7",
            "package": "test.mixin",
            "compatibilityLevel": "JAVA_17" if GAME_VERSION == "1.20.1" else "JAVA_21" if GAME_VERSION == "1.21.1" else "JAVA_25",
            "mixins": ["TargetMixin"],
            "injectors": {"defaultRequire": 1},
        }
        access_widener = (
            "accessWidener v2 named\n"
            "accessible method io/github/medianwwe1/mediansedge/fabric/FabricApiTestTarget hidden ()V\n"
        )
        with zipfile.ZipFile(mods / "median-fabric-runtime-smoke.jar", "w", zipfile.ZIP_DEFLATED) as archive:
            for file in sorted(classes.rglob("*.class")):
                archive.write(file, file.relative_to(classes).as_posix())
            archive.writestr("fabric.mod.json", json.dumps(metadata))
            archive.writestr("median-fabric-smoke.mixins.json", json.dumps(mixin_config))
            archive.writestr("median-fabric-smoke.accesswidener", access_widener)

        command = [
            str(java),
            f"-Dmedian.fabric.gameDir={profile}",
            f"-Dmedian.fabric.providerJar={RUNTIME / 'median-edge-fabric-provider.jar'}",
            f"-Dmedian.fabric.gameVersion={GAME_VERSION}",
            "-Dfabric.skipMcProvider=true",
            "-Dfabric.gameMappingNamespace=named",
            "-Dfabric.runtimeMappingNamespace=named",
            "-Dfabric.defaultModDistributionNamespace=named",
            "-Dfabric.side=client",
            "-cp",
            launch_classpath,
            "RuntimeSmokeLauncher",
        ]
        result = subprocess.run(command, text=True, capture_output=True, timeout=90)
        output = result.stdout + "\n" + result.stderr
        if result.returncode != 0 or "MEDIAN_FABRIC_SMOKE_OK" not in output:
            print(output)
            raise SystemExit(
                f"Fabric Loader smoke test failed with exit code {result.returncode}"
            )
        print(f"Fabric Loader, GameProvider ({GAME_VERSION}), Mixin, Access Widener and Fabric API base event smoke test passed")


if __name__ == "__main__":
    main()
