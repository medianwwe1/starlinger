package net.fabricmc.fabric.api.event;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.function.Function;
import net.minecraft.resources.Identifier;
import net.fabricmc.fabric.impl.base.event.ArrayBackedEvent;

public final class EventFactory {
    private EventFactory() { }

    public enum Behavior { INVOKE_ALL, FIRST_NON_NULL, STOP_ON_FALSE, STOP_ON_TRUE, ALL_TRUE, ANY_TRUE, CHAIN }
    public enum ExceptionHandling { PROPAGATE, SUPPRESS, SUPPRESS_AND_LOG, ADD_SUPPRESSED }

    public static <T> Event<T> create(Class<T> type) {
        return create(type, Behavior.INVOKE_ALL);
    }

    public static <T> Event<T> create(Class<T> type, Behavior behavior) {
        return create(type, behavior, ExceptionHandling.PROPAGATE);
    }

    public static <T> Event<T> create(Class<T> type, Behavior behavior, ExceptionHandling exceptions) {
        return createArrayBacked(type, invoker(type, behavior, exceptions));
    }

    public static <T> Function<T[], T> invoker(Class<T> type, Behavior behavior, ExceptionHandling exceptions) {
        if (type == null || behavior == null || exceptions == null) throw new NullPointerException();
        return listeners -> makeInvoker(type, listeners, behavior, exceptions, null, false);
    }

    public static <T> Function<T[], T> invokerUntil(Class<T> type, Object passValue, ExceptionHandling exceptions) {
        return listeners -> makeInvoker(type, listeners, Behavior.FIRST_NON_NULL, exceptions, passValue, true);
    }

    public static <T> Event<T> createArrayBacked(Class<? super T> type, Function<T[], T> invokerFactory) {
        return new ArrayBackedEvent<T>(type, invokerFactory);
    }

    public static <T> Event<T> createArrayBacked(Class<T> type, T emptyInvoker, Function<T[], T> invokerFactory) {
        return createArrayBacked(type, listeners -> listeners.length == 0 ? emptyInvoker
                : listeners.length == 1 ? listeners[0] : invokerFactory.apply(listeners));
    }

    public static <T> Event<T> createWithPhases(Class<? super T> type, Function<T[], T> invokerFactory,
                                                 Identifier... defaultPhases) {
        boolean foundDefault = false;
        for (int i = 0; i < defaultPhases.length; i++) {
            if (Event.DEFAULT_PHASE.equals(defaultPhases[i])) foundDefault = true;
            for (int j = i + 1; j < defaultPhases.length; j++) {
                if (defaultPhases[i].equals(defaultPhases[j])) throw new IllegalArgumentException("Duplicate event phase");
            }
        }
        if (!foundDefault) throw new IllegalArgumentException("The event phases must contain Event.DEFAULT_PHASE");
        Event<T> event = createArrayBacked(type, invokerFactory);
        for (int i = 1; i < defaultPhases.length; i++) event.addPhaseOrdering(defaultPhases[i - 1], defaultPhases[i]);
        return event;
    }

    public static String getHandlerName(Object handler) {
        return handler == null ? "null" : handler.getClass().getName();
    }

    public static void invalidate() { }
    public static boolean isProfilingEnabled() { return false; }

    private static <T> T makeInvoker(Class<T> type, T[] listeners, Behavior behavior,
                                      ExceptionHandling exceptions, Object passValue, boolean until) {
        final T[] snapshot = listeners.clone();
        InvocationHandler handler = (proxy, method, args) -> {
            if (method.getDeclaringClass() == Object.class) {
                if (method.getName().equals("toString")) return "MedianFabricEventInvoker[" + type.getName() + "]";
                if (method.getName().equals("hashCode")) return System.identityHashCode(proxy);
                if (method.getName().equals("equals")) return proxy == args[0];
            }
            Object[] callArgs = args == null ? new Object[0] : args.clone();
            Object result = behavior == Behavior.STOP_ON_FALSE || behavior == Behavior.ALL_TRUE ? Boolean.TRUE
                    : behavior == Behavior.STOP_ON_TRUE || behavior == Behavior.ANY_TRUE ? Boolean.FALSE
                    : behavior == Behavior.CHAIN && callArgs.length > 0 ? callArgs[0] : passValue;
            Throwable firstFailure = null;
            for (T listener : snapshot) {
                if (behavior == Behavior.CHAIN && callArgs.length > 0) callArgs[0] = result;
                try {
                    Object value = method.invoke(listener, callArgs);
                    if (!until && behavior == Behavior.FIRST_NON_NULL && value != null) return value;
                    if (until && value != passValue) return value;
                    if (behavior == Behavior.STOP_ON_FALSE && Boolean.FALSE.equals(value)) return false;
                    if (behavior == Behavior.STOP_ON_TRUE && Boolean.TRUE.equals(value)) return true;
                    if (behavior == Behavior.ALL_TRUE) result = Boolean.valueOf(Boolean.TRUE.equals(result) && Boolean.TRUE.equals(value));
                    if (behavior == Behavior.ANY_TRUE) result = Boolean.valueOf(Boolean.TRUE.equals(result) || Boolean.TRUE.equals(value));
                    if (behavior == Behavior.CHAIN) result = value;
                } catch (InvocationTargetException error) {
                    Throwable cause = error.getCause();
                    if (exceptions == ExceptionHandling.PROPAGATE) throw cause;
                    if (exceptions == ExceptionHandling.SUPPRESS_AND_LOG) cause.printStackTrace();
                    if (exceptions == ExceptionHandling.ADD_SUPPRESSED) {
                        if (firstFailure == null) firstFailure = cause;
                        else firstFailure.addSuppressed(cause);
                    }
                }
            }
            if (firstFailure != null) throw firstFailure;
            if (behavior == Behavior.CHAIN || behavior == Behavior.ALL_TRUE || behavior == Behavior.ANY_TRUE
                    || behavior == Behavior.STOP_ON_FALSE || behavior == Behavior.STOP_ON_TRUE) return result;
            return primitiveDefault(method.getReturnType());
        };
        Object proxy = Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[] { type }, handler);
        return type.cast(proxy);
    }

    private static Object primitiveDefault(Class<?> type) {
        if (!type.isPrimitive() || type == Void.TYPE) return null;
        if (type == Boolean.TYPE) return false;
        if (type == Character.TYPE) return '\0';
        if (type == Byte.TYPE) return (byte) 0;
        if (type == Short.TYPE) return (short) 0;
        if (type == Integer.TYPE) return 0;
        if (type == Long.TYPE) return 0L;
        if (type == Float.TYPE) return 0F;
        if (type == Double.TYPE) return 0D;
        return null;
    }
}
