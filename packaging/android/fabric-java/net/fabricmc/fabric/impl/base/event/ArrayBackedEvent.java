package net.fabricmc.fabric.impl.base.event;

import java.lang.reflect.Array;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.LinkedHashSet;
import java.util.function.Function;
import net.minecraft.resources.Identifier;
import net.fabricmc.fabric.api.event.Event;

public final class ArrayBackedEvent<T> extends Event<T> {
    private final Class<?> componentType;
    private final Function<T[], T> factory;
    private final Map<Identifier, List<T>> phases = new LinkedHashMap<>();
    private final Map<Identifier, Set<Identifier>> edges = new LinkedHashMap<>();
    private T[] handlers;

    @SuppressWarnings("unchecked")
    public ArrayBackedEvent(Class<? super T> type, Function<T[], T> factory) {
        this.componentType = type;
        this.factory = factory;
        phases.put(DEFAULT_PHASE, new ArrayList<T>());
        edges.put(DEFAULT_PHASE, new LinkedHashSet<Identifier>());
        this.handlers = (T[]) Array.newInstance(componentType, 0);
        update();
    }

    @Override
    public void register(T listener) {
        register(DEFAULT_PHASE, listener);
    }

    @Override
    public synchronized void register(Identifier phase, T listener) {
        if (phase == null || listener == null) throw new NullPointerException();
        phases.computeIfAbsent(phase, key -> new ArrayList<T>()).add(listener);
        edges.computeIfAbsent(phase, key -> new LinkedHashSet<Identifier>());
        update();
    }

    @Override
    public synchronized void addPhaseOrdering(Identifier first, Identifier second) {
        if (first == null || second == null) throw new NullPointerException();
        if (first.equals(second)) throw new IllegalArgumentException("A phase cannot depend on itself");
        phases.computeIfAbsent(first, key -> new ArrayList<T>());
        phases.computeIfAbsent(second, key -> new ArrayList<T>());
        edges.computeIfAbsent(first, key -> new LinkedHashSet<Identifier>());
        edges.computeIfAbsent(second, key -> new LinkedHashSet<Identifier>());
        boolean added = edges.get(first).add(second);
        try {
            update();
        } catch (IllegalArgumentException cycle) {
            if (added) edges.get(first).remove(second);
            update();
            throw cycle;
        }
    }

    @SuppressWarnings("unchecked")
    private void update() {
        List<Identifier> ordered = new ArrayList<>();
        Map<Identifier, Integer> indegree = new LinkedHashMap<>();
        for (Identifier phase : phases.keySet()) indegree.put(phase, 0);
        for (Set<Identifier> next : edges.values()) {
            for (Identifier phase : next) indegree.put(phase, indegree.get(phase) + 1);
        }
        Set<Identifier> emitted = new LinkedHashSet<>();
        while (ordered.size() < phases.size()) {
            List<Identifier> ready = new ArrayList<>();
            for (Map.Entry<Identifier, Integer> entry : indegree.entrySet()) {
                if (!emitted.contains(entry.getKey()) && entry.getValue() == 0) ready.add(entry.getKey());
            }
            if (ready.isEmpty()) {
                // Fabric tolerates incompatible phase constraints instead of making event dispatch unusable.
                // Break a cycle deterministically; all acyclic constraints that remain are still respected.
                for (Identifier phase : phases.keySet()) {
                    if (!emitted.contains(phase)) ready.add(phase);
                }
            }
            Collections.sort(ready);
            Identifier phase = ready.get(0);
            emitted.add(phase);
            ordered.add(phase);
            for (Identifier next : edges.get(phase)) {
                if (!emitted.contains(next)) indegree.put(next, indegree.get(next) - 1);
            }
        }
        List<T> merged = new ArrayList<>();
        for (Identifier phase : ordered) merged.addAll(phases.get(phase));
        handlers = (T[]) Array.newInstance(componentType, merged.size());
        handlers = merged.toArray(handlers);
        invoker = factory.apply(handlers.clone());
    }
}
