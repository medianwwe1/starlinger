package io.github.juanluci.starling;

/**
 * Narrow JNI boundary between a future Java/ART mod guest and the Rust game host.
 *
 * This class does not load or execute JAR files. A guest runtime uses these calls after it has
 * created a mod session; the Rust side validates every command and owns registrations/events.
 */
public final class JavaModBridge {
    private JavaModBridge() {}

    /** Start an isolated mod session. Returns null on success, otherwise an error message. */
    public static native String nativeStart(String modId);

    /** Submit one JSON GuestCommand. Returns null on success, otherwise an error message. */
    public static native String nativeCommand(String modId, String commandJson);

    /** Poll one engine event as JSON, or return null when no event is waiting. */
    public static native String nativePollEvent(String modId);

    /** End the session and discard its queued events. */
    public static native void nativeStop(String modId);

    public static String start(String modId) {
        return nativeStart(modId);
    }

    public static String command(String modId, String commandJson) {
        return nativeCommand(modId, commandJson);
    }

    public static String pollEvent(String modId) {
        return nativePollEvent(modId);
    }

    public static void stop(String modId) {
        nativeStop(modId);
    }
}
