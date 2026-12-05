package net.fabricmc.fabric.api.event;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.lang.reflect.Proxy;
import java.util.LinkedHashMap;
import java.util.Map;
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
        Method method = functionalMethod(type);
        validateBehavior(method, behavior);
        if (exceptions == null) throw new NullPointerException("exceptions");
        return listeners -> makeInvoker(type, method, listeners, behavior, exceptions, null, false);
    }

    public static <T> Function<T[], T> invokerUntil(Class<T> type, Object passValue, ExceptionHandling exceptions) {
        Method method = functionalMethod(type);
        if (method.getReturnType() == Void.TYPE || method.getReturnType().isPrimitive()) {
            throw new IllegalArgumentException("invokerUntil requires a reference return type");
        }
        if (passValue != null && !method.getReturnType().isInstance(passValue)) {
            throw new IllegalArgumentException("passValue is not an instance of " + method.getReturnType().getName());
        }
        if (exceptions == null) throw new NullPointerException("exceptions");
        return listeners -> makeInvoker(type, method, listeners, Behavior.FIRST_NON_NULL,
                exceptions, passValue, true);
    }

    public static <T> Event<T> createArrayBacked(Class<? super T> type, Function<T[], T> invokerFactory) {
        if (type == null || invokerFactory == null) throw new NullPointerException();
        if (!type.isInterface()) throw new IllegalArgumentException("Listener type must be an interface");
        return new ArrayBackedEvent<T>(type, invokerFactory);
    }

    public static <T> Event<T> createArrayBacked(Class<T> type, T emptyInvoker, Function<T[], T> invokerFactory) {
        if (emptyInvoker == null || invokerFactory == null) throw new NullPointerException();
        return createArrayBacked(type, listeners -> listeners.length == 0 ? emptyInvoker
                : listeners.length == 1 ? listeners[0] : invokerFactory.apply(listeners));
    }

    public static <T> Event<T> createWithPhases(Class<? super T> type, Function<T[], T> invokerFactory,
                                                 Identifier... defaultPhases) {
        if (defaultPhases == null) throw new NullPointerException("defaultPhases");
        boolean foundDefault = false;
        Map<Identifier, Boolean> seen = new LinkedHashMap<>();
        for (Identifier phase : defaultPhases) {
            if (phase == null) throw new NullPointerException("phase");
            if (seen.put(phase, Boolean.TRUE) != null) {
                throw new IllegalArgumentException("Duplicate event phase: " + phase);
            }
            if (Event.DEFAULT_PHASE.equals(phase)) foundDefault = true;
        }
        if (!foundDefault) throw new IllegalArgumentException("The event phases must contain Event.DEFAULT_PHASE");
        Event<T> event = createArrayBacked(type, invokerFactory);
        for (int i = 1; i < defaultPhases.length; i++) {
            event.addPhaseOrdering(defaultPhases[i - 1], defaultPhases[i]);
        }
        return event;
    }

    public static String getHandlerName(Object handler) {
        return handler == null ? "null" : handler.getClass().getName();
    }

    public static void invalidate() { }
    public static boolean isProfilingEnabled() { return false; }

    private static Method functionalMethod(Class<?> type) {
        if (type == null) throw new NullPointerException("type");
        if (!type.isInterface()) throw new IllegalArgumentException("Listener type must be an interface");
        Map<String, Method> methods = new LinkedHashMap<>();
        for (Method method : type.getMethods()) {
            if (!Modifier.isAbstract(method.getModifiers()) || method.isDefault()
                    || method.getDeclaringClass() == Object.class) continue;
            StringBuilder key = new StringBuilder(method.getName()).append('(');
            for (Class<?> parameter : method.getParameterTypes()) key.append(parameter.getName()).append(';');
            key.append(')');
            methods.put(key.toString(), method);
        }
        if (methods.size() != 1) {
            throw new IllegalArgumentException("Listener type must have exactly one abstract method: " + type.getName());
        }
        return methods.values().iterator().next();
    }

    private static void validateBehavior(Method method, Behavior behavior) {
        if (behavior == null) throw new NullPointerException("behavior");
        Class<?> result = method.getReturnType();
        switch (behavior) {
            case INVOKE_ALL:
                if (result != Void.TYPE) throw new IllegalArgumentException("INVOKE_ALL requires a void listener method");
                break;
            case FIRST_NON_NULL:
                if (result == Void.TYPE || result.isPrimitive()) throw new IllegalArgumentException("FIRST_NON_NULL requires a reference return type");
                break;
            case STOP_ON_FALSE:
            case STOP_ON_TRUE:
            case ALL_TRUE:
            case ANY_TRUE:
                if (result != Boolean.TYPE && result != Boolean.class) throw new IllegalArgumentException(behavior + " requires a boolean listener method");
                break;
            case CHAIN:
                Class<?>[] parameters = method.getParameterTypes();
                if (result == Void.TYPE || parameters.length == 0 || parameters[0] != result) {
                    throw new IllegalArgumentException("CHAIN requires its first parameter to have the listener method's return type");
                }
                break;
            default:
                throw new IllegalArgumentException("Unsupported event behavior: " + behavior);
        }
    }

    private static <T> T makeInvoker(Class<T> type, Method method, T[] listeners, Behavior behavior,
                                      ExceptionHandling exceptions, Object passValue, boolean until) {
        final T[] snapshot = listeners.clone();
        InvocationHandler handler = (proxy, called, args) -> {
            if (called.getDeclaringClass() == Object.class) {
                if (called.getName().equals("toString")) return "MedianFabricEventInvoker[" + type.getName() + "]";
                if (called.getName().equals("hashCode")) return System.identityHashCode(proxy);
                if (called.getName().equals("equals")) return proxy == args[0];
            }
            if (!called.equals(method)) throw new UnsupportedOperationException("Unexpected event method: " + called);
            Object[] callArgs = args == null ? new Object[0] : args.clone();
            Object result = behavior == Behavior.STOP_ON_FALSE || behavior == Behavior.ALL_TRUE ? Boolean.TRUE
                    : behavior == Behavior.STOP_ON_TRUE || behavior == Behavior.ANY_TRUE ? Boolean.FALSE
                    : behavior == Behavior.CHAIN && callArgs.length > 0 ? callArgs[0] : passValue;
            Exception firstFailure = null;
            for (T listener : snapshot) {
                if (behavior == Behavior.CHAIN && callArgs.length > 0) callArgs[0] = result;
                try {
                    Object value = method.invoke(listener, callArgs);
                    if (until && value != passValue) return value;
                    if (!until && behavior == Behavior.FIRST_NON_NULL && value != null) return value;
                    if (behavior == Behavior.STOP_ON_FALSE && Boolean.FALSE.equals(value)) return false;
                    if (behavior == Behavior.STOP_ON_TRUE && Boolean.TRUE.equals(value)) return true;
                    if (behavior == Behavior.ALL_TRUE) result = Boolean.valueOf(Boolean.TRUE.equals(result) && Boolean.TRUE.equals(value));
                    if (behavior == Behavior.ANY_TRUE) result = Boolean.valueOf(Boolean.TRUE.equals(result) || Boolean.TRUE.equals(value));
                    if (behavior == Behavior.CHAIN) result = value;
                } catch (InvocationTargetException error) {
                    Throwable cause = error.getCause();
                    if (cause instanceof Error) throw cause;
                    if (!(cause instanceof Exception)) throw cause;
                    Exception failure = (Exception) cause;
                    if (exceptions == ExceptionHandling.PROPAGATE) throw failure;
                    if (exceptions == ExceptionHandling.SUPPRESS_AND_LOG) failure.printStackTrace(System.err);
                    if (exceptions == ExceptionHandling.ADD_SUPPRESSED) {
                        if (firstFailure == null) firstFailure = failure;
                        else firstFailure.addSuppressed(failure);
                    }
                } catch (IllegalAccessException error) {
                    throw new IllegalStateException("Could not invoke Fabric event listener " + listener.getClass().getName(), error);
                }
            }
            if (firstFailure != null) throw firstFailure;
            if (until) return passValue;
            if (behavior == Behavior.CHAIN || behavior == Behavior.ALL_TRUE || behavior == Behavior.ANY_TRUE
                    || behavior == Behavior.STOP_ON_FALSE || behavior == Behavior.STOP_ON_TRUE) return result;
            return null;
        };
        Object proxy = Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[] { type }, handler);
        return type.cast(proxy);
    }
}
