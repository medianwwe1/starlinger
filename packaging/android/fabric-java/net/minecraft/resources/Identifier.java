package net.minecraft.resources;

import java.io.Serializable;
import java.util.Objects;

public final class Identifier implements Comparable<Identifier>, Serializable {
    private static final long serialVersionUID = 1L;
    private final String namespace;
    private final String path;

    private Identifier(String namespace, String path) {
        if (!valid(namespace) || !valid(path)) throw new IllegalArgumentException("Invalid identifier");
        this.namespace = namespace;
        this.path = path;
    }

    private static boolean valid(String value) {
        if (value == null || value.isEmpty()) return false;
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (!(c >= 'a' && c <= 'z') && !(c >= '0' && c <= '9')
                    && c != '_' && c != '-' && c != '.' && c != '/') return false;
        }
        return true;
    }

    public static Identifier fromNamespaceAndPath(String namespace, String path) {
        return new Identifier(namespace, path);
    }

    public static Identifier parse(String value) {
        Identifier result = tryParse(value);
        if (result == null) throw new IllegalArgumentException("Invalid identifier: " + value);
        return result;
    }

    public static Identifier tryParse(String value) {
        if (value == null) return null;
        int split = value.indexOf(':');
        return split < 0 ? tryParse("minecraft:" + value)
                : safeCreate(value.substring(0, split), value.substring(split + 1));
    }

    private static Identifier safeCreate(String namespace, String path) {
        try {
            return new Identifier(namespace, path);
        } catch (RuntimeException ignored) {
            return null;
        }
    }

    public static Identifier withDefaultNamespace(String path) {
        return fromNamespaceAndPath("minecraft", path);
    }

    public String getNamespace() {
        return namespace;
    }

    public String getPath() {
        return path;
    }

    @Override
    public String toString() {
        return namespace + ":" + path;
    }

    @Override
    public int compareTo(Identifier other) {
        int result = namespace.compareTo(other.namespace);
        return result != 0 ? result : path.compareTo(other.path);
    }

    @Override
    public boolean equals(Object other) {
        if (this == other) return true;
        if (!(other instanceof Identifier)) return false;
        Identifier that = (Identifier) other;
        return namespace.equals(that.namespace) && path.equals(that.path);
    }

    @Override
    public int hashCode() {
        return Objects.hash(namespace, path);
    }
}
