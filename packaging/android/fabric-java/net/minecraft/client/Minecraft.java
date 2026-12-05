package net.minecraft.client;

import java.util.Queue;
import java.util.concurrent.ConcurrentLinkedQueue;

public final class Minecraft {
    private static final Minecraft INSTANCE = new Minecraft();
    private final Queue<Runnable> tasks = new ConcurrentLinkedQueue<>();
    private volatile Thread gameThread;

    private Minecraft() {
        gameThread = Thread.currentThread();
    }

    public static Minecraft getInstance() {
        return INSTANCE;
    }

    private volatile boolean paused;

    public boolean isPaused() {
        return paused;
    }

    public void setPaused(boolean paused) {
        this.paused = paused;
    }

    public boolean isSameThread() {
        return Thread.currentThread() == gameThread;
    }

    public void execute(Runnable task) {
        if (task == null) throw new NullPointerException("task");
        if (isSameThread()) task.run();
        else tasks.add(task);
    }

    public void runTasks() {
        gameThread = Thread.currentThread();
        Runnable task;
        while ((task = tasks.poll()) != null) task.run();
    }
}
