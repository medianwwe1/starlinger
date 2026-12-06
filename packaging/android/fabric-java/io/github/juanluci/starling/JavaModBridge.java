package io.github.juanluci.starling;

/**
 * JNI bridge exposed inside the embedded OpenJDK class loader.
 *
 * The Rust engine owns all world state. Java-side adapters submit bounded commands and consume
 * subscribed events through this class; the bridge never exposes Rust pointers or engine memory.
 */
public final class JavaModBridge {
    private JavaModBridge() {}

    public static native String nativeStart(String modId);
    public static native String nativeCommand(String modId, String commandJson);
    public static native String nativePollEvent(String modId);
    public static native void nativeStop(String modId);

    public static void start(String modId) {
        String error = nativeStart(modId);
        if (error != null) throw new IllegalStateException(error);
    }

    public static void command(String modId, String commandJson) {
        String error = nativeCommand(modId, commandJson);
        if (error != null) throw new IllegalStateException(error);
    }

    public static String pollEvent(String modId) {
        return nativePollEvent(modId);
    }

    public static void stop(String modId) {
        nativeStop(modId);
    }

    public static void ready(String modId) {
        command(modId, "{\"type\":\"ready\"}");
    }

    public static void fail(String modId, String message) {
        command(modId, "{\"type\":\"fail\",\"message\":\"" + escape(message) + "\"}");
    }

    public static void subscribe(String modId, String event) {
        command(modId, "{\"type\":\"subscribe\",\"event\":\"" + escape(event) + "\"}");
    }

    public static void emit(String modId, String event, byte[] payload) {
        StringBuilder encoded = new StringBuilder(payload.length * 2);
        for (byte value : payload) encoded.append(String.format("%02x", value & 0xff));
        command(modId, "{\"type\":\"emit_event\",\"event\":\"" + escape(event)
                + "\",\"payload\":[");
        StringBuilder json = new StringBuilder("{\"type\":\"emit_event\",\"event\":\"")
                .append(escape(event)).append("\",\"payload\":[");
        for (int i = 0; i < payload.length; i++) {
            if (i != 0) json.append(',');
            json.append(payload[i] & 0xff);
        }
        json.append("]}");
        command(modId, json.toString());
    }

    private static String escape(String value) {
        if (value == null) return "";
        StringBuilder out = new StringBuilder(value.length() + 8);
        for (int i = 0; i < value.length(); i++) {
            char ch = value.charAt(i);
            switch (ch) {
                case '\\': out.append("\\\\"); break;
                case '"': out.append("\\\""); break;
                case '\n': out.append("\\n"); break;
                case '\r': out.append("\\r"); break;
                case '\t': out.append("\\t"); break;
                default:
                    if (ch < 0x20) out.append(String.format("\\u%04x", (int) ch));
                    else out.append(ch);
            }
        }
        return out.toString();
    }
}
