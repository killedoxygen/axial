package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.util.*;

/** What the transformers of this launch change. Plugins choose it from settings and other mods, so files alone cannot tell. */
final class Decisions {
    static final String MIXIN = "org.spongepowered.asm.mixin.";
    /** Sees Mixin's classes. Null where no loader uses Mixin. */
    static volatile ClassLoader mixins = Decisions.class.getClassLoader();
    static final List<String> transformers = new ArrayList<>();
    static final Plugins plugins = new Plugins();
    /** Set where Mixin has yet to read its classes. */
    static volatile Object waiting;

    private Decisions() {}

    /**
     * Who transforms this game, then each class that mixins change with a digest of those mixins in their order. Null
     * while Mixin has not chosen yet.
     */
    static byte[] choices() throws ReflectiveOperationException {
        Map<String, String> changes = new TreeMap<>();
        if (mixins != null) {
            Object processor = processor(environment());
            if (processor == null || !Configs.prepared(processor)) return null;
            Method name = Class.forName(MIXIN + "extensibility.IMixinInfo", false, mixins).getMethod("getClassName");
            for (Object config : (List<?>) field(processor, "configs")) for (Map.Entry<?, ?> target : ((Map<?, ?>) field(config, "mixinMapping")).entrySet()) {
                StringBuilder all = new StringBuilder(changes.getOrDefault(target.getKey(), ""));
                for (Object mixin : (List<?>) target.getValue()) {
                    String own = (String) name.invoke(mixin);
                    // Another version of a mod can have the same mixins with other contents.
                    all.append(own).append(Configs.left(own) ? "?" : "\n");
                }
                changes.put((String) target.getKey(), UUID.nameUUIDFromBytes(all.toString().getBytes(StandardCharsets.UTF_8)).toString());
            }
        }
        return write(changes);
    }

    static byte[] write(Map<String, String> changes) {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (DataOutputStream out = new DataOutputStream(bytes)) {
            out.writeInt(transformers.size());
            for (String name : transformers) out.writeUTF(name);
            for (Map.Entry<String, String> change : changes.entrySet()) {
                out.writeUTF(change.getKey());
                out.writeUTF(change.getValue());
            }
        } catch (IOException impossible) {
            throw new UncheckedIOException(impossible);
        }
        return bytes.toByteArray();
    }

    /** The classes that other mixins change here than there. Null where other transformers run. */
    static Set<String> differences(byte[] here, byte[] there) {
        List<String> one = new ArrayList<>(), other = new ArrayList<>();
        Map<String, String> ours = read(here, one), theirs = read(there, other);
        if (!one.equals(other)) return null;
        Set<String> names = new HashSet<>(ours.keySet());
        names.addAll(theirs.keySet());
        names.removeIf(name -> Objects.equals(ours.get(name), theirs.get(name)));
        return names;
    }

    private static Map<String, String> read(byte[] choices, List<String> transformers) {
        Map<String, String> all = new HashMap<>();
        try (DataInputStream in = new DataInputStream(new ByteArrayInputStream(choices))) {
            for (int left = in.readInt(); left > 0; left--) transformers.add(in.readUTF());
            while (in.available() > 0) all.put(in.readUTF(), in.readUTF());
        } catch (IOException impossible) {
            throw new UncheckedIOException(impossible);
        }
        return all;
    }

    private static Object environment() throws ReflectiveOperationException {
        return Class.forName(MIXIN + "MixinEnvironment", true, mixins).getMethod("getCurrentEnvironment").invoke(null);
    }

    /** What holds the configs of Mixin. Null before a loader starts it. */
    private static Object processor(Object environment) throws ReflectiveOperationException {
        Object transformer = transformer(environment);
        try {
            return transformer == null ? null : field(transformer, "processor");
        } catch (NoSuchFieldException older) {
            return transformer;
        }
    }

    private static Object transformer(Object environment) throws ReflectiveOperationException {
        return environment.getClass().getMethod("getActiveTransformer").invoke(environment);
    }

    /** What Mixin puts between ModLauncher and itself. Other loaders have nothing there. */
    @SuppressWarnings("unchecked")
    private static List<Object> handlers() throws ReflectiveOperationException {
        Object launcher;
        try {
            launcher = Class.forName("cpw.mods.modlauncher.Launcher", true, mixins).getField("INSTANCE").get(null);
        } catch (ClassNotFoundException other) {
            return Collections.emptyList();
        }
        Object known = launcher.getClass().getMethod("environment").invoke(launcher),
            plugin = ((Optional<?>) known.getClass().getMethod("findLaunchPlugin", String.class).invoke(known, "mixin")).get();
        return (List<Object>) field(plugin, "processors");
    }

    /** ModLauncher starts Mixin with the first class that it transforms. A class that Mixin only reads starts it as well. */
    private static Object started() throws ReflectiveOperationException {
        Object environment = environment();
        if (transformer(environment) != null) return environment;
        for (Object handler : handlers()) if (handler.getClass().getSimpleName().equals("MixinTransformationHandler"))
            for (Method method : handler.getClass().getMethods())
                if (method.getName().equals("processClass") && method.getParameterTypes().length == 4) method.invoke(handler, null, null, null, "mixin");
        return environment;
    }

    /**
     * Mixin's list of loaded classes asks ModLauncher for every class, even for one that no archive has. Mixin cannot
     * change that one, yet it would read all of its own classes first.
     */
    static void spare(List<Object> handlers) throws ReflectiveOperationException {
        synchronized (handlers) {
            for (int i = 0; i < handlers.size(); i++) {
                Object handler = handlers.get(i);
                if (!handler.getClass().getSimpleName().equals("ModLauncherClassTracker")) continue;
                Class<?> type = Class.forName("org.spongepowered.asm.launch.IClassProcessor", false, handler.getClass().getClassLoader());
                handlers.set(i, Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{type}, (proxy, method, arguments) -> {
                    try {
                        Object phases = method.invoke(handler, arguments);
                        return method.getName().equals("handlesClass") && (boolean) arguments[1] ? null : phases;
                    } catch (InvocationTargetException failure) {
                        throw failure.getCause();
                    }
                }));
            }
        }
    }

    /** Keeps what the plugins of this launch answer. */
    static void listen() throws ReflectiveOperationException {
        if (mixins == null) return;
        Object environment = started(), processor = processor(environment);
        if (processor != null) plugins.listen(environment, processor);
    }

    /** Whether those plugins still answer the same, without the rest of Mixin's preparation. */
    static boolean repeat(byte[] answers) throws ReflectiveOperationException {
        if (mixins == null || answers.length == 0) return false;
        Object environment = started(), processor = processor(environment);
        if (processor == null || !Plugins.repeat(environment, processor, answers)) return false;
        spare(handlers());
        waiting = processor;
        return true;
    }

    /** The table serves from here on. */
    static void follow() throws ReflectiveOperationException {
        if (mixins != null) Configs.follow(processor(environment()));
    }

    static boolean prepared() {
        Object processor = waiting;
        try {
            return processor == null || Configs.prepared(processor);
        } catch (ReflectiveOperationException impossible) {
            return true;
        }
    }

    static Object field(Object owner, String name) throws ReflectiveOperationException {
        for (Class<?> type = owner.getClass(); type != null; type = type.getSuperclass()) for (Field field : type.getDeclaredFields()) if (field.getName().equals(name)) {
            field.setAccessible(true);
            return field.get(owner);
        }
        throw new NoSuchFieldException(name);
    }
}
