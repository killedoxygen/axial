package axial.load;

import java.io.*;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;

/**
 * The configs of Mixin. Mods of old versions add some after the game began, and no linked class has their changes. The
 * same holds for a game that has other mods than the linked one.
 */
final class Configs {
    private static final Set<Object> known = Collections.newSetFromMap(new IdentityHashMap<>());
    private static final Set<String> targets = ConcurrentHashMap.newKeySet();
    private static final List<String> packages = new CopyOnWriteArrayList<>();
    private static List<?> all;
    private static volatile int seen;
    /** Those that nothing prepared yet. Only set for a fork. */
    private static Set<?> waiting;

    /**
     * Names each class that a mod brings or changes itself, for every mod that came or went since the game was linked. An
     * empty name stands for those that nobody can read any more. What they brought has no archive here.
     */
    private static final String OTHERS = System.getProperty("axial.others");
    private static ClassLoader archives;

    static {
        if (OTHERS != null) try {
            Set<String> names = new HashSet<>(Files.readAllLines(Paths.get(OTHERS)));
            if (names.remove("")) archives = Thread.currentThread().getContextClassLoader();
            leave(names);
        } catch (IOException missing) {
            throw new UncheckedIOException(missing);
        }
    }

    private Configs() {}

    static boolean others() { return OTHERS != null; }

    /** The loader changes the classes that are different here, and the table serves the rest. False if nothing compares. */
    static boolean leave(byte[] here, byte[] there) {
        Set<String> names = OTHERS == null ? null : Decisions.differences(here, there);
        if (names != null) leave(names);
        return names != null;
    }

    /** Some changes of Axial need each other, so the table serves the classes of all of them or none. */
    private static void leave(Set<String> names) {
        targets.addAll(names);
        ByteBuffer known = Found.about("together");
        if (known != null) for (String line : Found.text(known).split("\n")) {
            List<String> group = Arrays.asList(line.split(" "));
            if (group.stream().anyMatch(Configs::left)) targets.addAll(group);
        }
    }

    /** Mixin can add inner classes to a target. Only the class that Axial made another one for asks for it. */
    static boolean left(String name) {
        if (!targets.isEmpty() && !name.contains("$axial$")) for (int end = name.length(); end > 0; end = name.lastIndexOf('$', end - 1)) if (targets.contains(name.substring(0, end))) return true;
        return false;
    }

    private static boolean gone(String name) {
        for (int end = name.length(); end > 0; end = name.lastIndexOf('$', end - 1)) if (archives.getResource(name.substring(0, end).replace('.', '/') + ".class") != null) return false;
        return true;
    }

    /** Mixin prepares all configs of a phase at once. Its forks for old versions prepare one with the next class after its phase began. */
    static boolean prepared(Object processor) throws ReflectiveOperationException {
        try {
            Object environment = Decisions.field(processor, "currentEnvironment");
            return environment != null && Decisions.last(environment);
        } catch (NoSuchFieldException fork) {
            return !ready(waiting());
        }
    }

    private static Set<?> waiting() throws ReflectiveOperationException {
        return (Set<?>) Class.forName(Decisions.MIXIN + "Mixins", true, Decisions.mixins).getMethod("getConfigs").invoke(null);
    }

    private static boolean ready(Set<?> waiting) throws ReflectiveOperationException {
        if (waiting.isEmpty()) return false;
        Object[] handles;
        synchronized (waiting) {
            handles = waiting.toArray();
        }
        for (Object handle : handles) {
            Object config = handle.getClass().getMethod("getConfig").invoke(handle);
            Object environment = Class.forName(Decisions.MIXIN + "extensibility.IMixinConfig", false, Decisions.mixins).getMethod("getEnvironment").invoke(config);
            Object phase = environment.getClass().getMethod("getPhase").invoke(environment);
            if ((boolean) phase.getClass().getMethod("hasReached").invoke(phase)) return true;
        }
        return false;
    }

    /** From here on, any other config is a late one. Only for a caller that keeps other threads out of Mixin. */
    static void follow(Object processor) throws ReflectiveOperationException {
        List<?> configs = (List<?>) Decisions.field(processor, "configs");
        known.addAll(configs);
        try {
            known.addAll((List<?>) Decisions.field(processor, "pendingConfigs"));
        } catch (NoSuchFieldException fork) {
            waiting = waiting();
        }
        seen = configs.size();
        all = configs;
    }

    /** Whether a late config can change this class. The path of the loader then has every change. */
    static boolean late(String name) {
        if (name.contains("$axial$")) return false;
        if (left(name) || archives != null && gone(name)) return true;
        if (all == null) return false;
        try {
            // This class makes the fork prepare it.
            if (waiting != null && ready(waiting)) return true;
            if (all.size() != seen) learn();
        } catch (ReflectiveOperationException | RuntimeException unknown) {
            return true;
        }
        if (left(name)) return true;
        for (String owned : packages) if (name.startsWith(owned)) return true;
        return false;
    }

    private static synchronized void learn() throws ReflectiveOperationException {
        Object[] configs = all.toArray();
        Set<String> changed = new HashSet<>();
        for (Object config : configs) if (known.add(config)) {
            for (Object target : ((Map<?, ?>) Decisions.field(config, "mixinMapping")).keySet()) changed.add((String) target);
            String owned = (String) Decisions.field(config, "mixinPackage");
            // A config can have no classes at all.
            if (owned != null && !owned.isEmpty()) packages.add(owned);
        }
        leave(changed);
        seen = configs.length;
    }
}
