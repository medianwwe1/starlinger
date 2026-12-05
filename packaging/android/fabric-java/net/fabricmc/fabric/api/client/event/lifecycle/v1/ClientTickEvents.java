package net.fabricmc.fabric.api.client.event.lifecycle.v1;

import net.minecraft.client.Minecraft;
import net.minecraft.client.multiplayer.ClientLevel;
import net.fabricmc.fabric.api.event.Event;
import net.fabricmc.fabric.api.event.EventFactory;

public final class ClientTickEvents {
    private ClientTickEvents() { }

    public static final Event<StartTick> START_CLIENT_TICK = EventFactory.create(StartTick.class);
    public static final Event<EndTick> END_CLIENT_TICK = EventFactory.create(EndTick.class);
    public static final Event<StartLevelTick> START_LEVEL_TICK = EventFactory.create(StartLevelTick.class);
    public static final Event<EndLevelTick> END_LEVEL_TICK = EventFactory.create(EndLevelTick.class);

    @FunctionalInterface
    public interface StartTick {
        void onStartTick(Minecraft client);
    }

    @FunctionalInterface
    public interface EndTick {
        void onEndTick(Minecraft client);
    }

    @FunctionalInterface
    public interface StartLevelTick {
        void onStartTick(ClientLevel level);
    }

    @FunctionalInterface
    public interface EndLevelTick {
        void onEndTick(ClientLevel level);
    }

    public static void fireStart(boolean paused) {
        Minecraft client = Minecraft.getInstance();
        client.setPaused(paused);
        client.runTasks();
        START_CLIENT_TICK.invoker().onStartTick(client);
    }

    public static void fireEnd() {
        END_CLIENT_TICK.invoker().onEndTick(Minecraft.getInstance());
    }
}
