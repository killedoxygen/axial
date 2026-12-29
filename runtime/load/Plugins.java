package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.util.*;

/**
 * What the plugins of mods tell Mixin about its classes. Mixin asks only while it reads every one of those classes,
 * and a linked launch needs none of them. The run that links keeps each question with its answer. Play asks again.
 */
final class Plugins {
    private static final String INTERFACE = "org.spongepowered.asm.mixin.extensibility.IMixinConfigPlugin";
    private static final int APPLIES = 0, BRINGS = 1, ACCEPTS = 2;

    /** Targets that a plugin receives. One that reads them decides from more than the record holds. */
    private static final class Targets extends AbstractSet<String> {
        private final Set<String> all;
        boolean read;

        Targets(Set<String> all) { this.all = all; }

        private Set<String> all() {
            read = true;
            return all;
        }

        @Override public Iterator<String> iterator() { return all().iterator(); }
        @Override public int size() { return all().size(); }
        @Override public boolean contains(Object name) { return all().contains(name); }
        @Override public boolean add(String name) { return all().add(name); }
        @Override public boolean remove(Object name) { return all().remove(name); }
    }

    /**
     * What a plugin of this launch answered. Mixin gets it once it reads its classes after all. No game asks a plugin
     * twice, and its code would run while other threads already load the game.
     */
    private static final class Answers implements InvocationHandler {
        private final Object owner, plugin;
        private final Map<Object, Object> given = new HashMap<>();
        private int left;

        Answers(Object owner) throws ReflectiveOperationException {
            this.owner = owner;
            plugin = Decisions.field(owner, "plugin");
        }

        private static Object question(Method method, Object[] arguments) { return method.getName().equals("shouldApplyMixin") ? Arrays.asList(arguments) : method.getName(); }

        Object ask(Method method, Object... arguments) throws ReflectiveOperationException {
            Object answer = method.invoke(plugin, arguments);
            given.put(question(method, arguments), answer);
            Class<?> type = method.getDeclaringClass();
            if (left++ == 0) set(owner, Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{type}, this));
            return answer;
        }

        @Override public Object invoke(Object proxy, Method method, Object[] arguments) throws Throwable {
            Object question = question(method, arguments);
            if (!given.containsKey(question)) try {
                return method.invoke(plugin, arguments);
            } catch (InvocationTargetException failure) {
                throw failure.getCause();
            }
            // Mixin knows everything now. A mod can have put something else here.
            if (--left == 0 && Decisions.field(owner, "plugin") == proxy) set(owner, plugin);
            return given.get(question);
        }
    }

    private final List<Object[]> asked = new ArrayList<>();
    /** The owner of each replaced field with the plugin that belongs there. */
    private final Map<Object, Object> replaced = new IdentityHashMap<>();
    private List<?> configs = Collections.emptyList();
    private boolean unrepeatable;

    /** Chooses the configs of this launch, under the same locks as Mixin itself, and leaves them unread. */
    private static List<?> select(Object environment, Object processor) throws ReflectiveOperationException {
        Object phase = Decisions.field(processor, "currentEnvironment");
        // Configs that Mixin has read already chose without a record, in this phase or in an earlier one.
        if (phase != null && Decisions.last(phase) || !((List<?>) Decisions.field(processor, "configs")).isEmpty()) return null;
        Method select = processor.getClass().getDeclaredMethod("selectConfigs", environment.getClass());
        select.setAccessible(true);
        try {
            select.invoke(processor, environment);
        } catch (InvocationTargetException failure) {
            throw Plugins.<RuntimeException>unchecked(failure.getCause());
        }
        return new ArrayList<Object>((List<?>) Decisions.field(processor, "pendingConfigs"));
    }

    /**
     * Lets Mixin read the classes of the chosen configs now, as it does for the class that makes it choose them. A plugin
     * can start threads, and with one of those as the first the next plugin would not find its own files.
     */
    private static void read(Object environment, Object processor) throws ReflectiveOperationException {
        Method read = processor.getClass().getDeclaredMethod("checkSelect", environment.getClass());
        read.setAccessible(true);
        try {
            read.invoke(processor, environment);
        } catch (InvocationTargetException failure) {
            throw Plugins.<RuntimeException>unchecked(failure.getCause());
        }
    }

    @SuppressWarnings("unchecked")
    private static <T extends Throwable> T unchecked(Throwable failure) throws T { throw (T) failure; }

    /** A plugin can load classes. Mixin leaves those alone while it holds this lock. */
    private static boolean locked(Object environment, Object processor, Decisions.Task<Boolean> task) throws ReflectiveOperationException {
        Object lock = Decisions.field(processor, "lock");
        return Decisions.locked(environment, processor, () -> {
            lock.getClass().getMethod("push").invoke(lock);
            try {
                return task.run();
            } finally {
                lock.getClass().getMethod("pop").invoke(lock);
            }
        });
    }

    /** The field that holds the plugin: in the config itself, or since Mixin 0.8.3 in a handle. */
    private static Object owner(Object config) throws ReflectiveOperationException {
        Object plugin = Decisions.field(config, "plugin");
        return plugin == null || Class.forName(INTERFACE, false, config.getClass().getClassLoader()).isInstance(plugin) ? config : plugin;
    }

    /** The plugin of a mod, also while this listens to it. */
    Object of(Object config) throws ReflectiveOperationException {
        Object owner = owner(config);
        return replaced.getOrDefault(owner, Decisions.field(owner, "plugin"));
    }

    void listen(Object environment, Object processor) throws ReflectiveOperationException {
        locked(environment, processor, () -> {
            List<?> selected = select(environment, processor);
            if (selected == null) return unrepeatable = true;
            configs = selected;
            for (int i = 0; i < selected.size(); i++) {
                int config = i;
                Object owner = owner(selected.get(i)), plugin = Decisions.field(owner, "plugin");
                if (plugin == null || replaced.putIfAbsent(owner, plugin) != null) continue;
                Class<?> type = Class.forName(INTERFACE, false, owner.getClass().getClassLoader());
                set(owner, Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{type}, (proxy, method, arguments) -> ask(config, plugin, method, arguments)));
            }
            read(environment, processor);
            return true;
        });
    }

    private static void set(Object owner, Object plugin) throws ReflectiveOperationException {
        Field field = owner.getClass().getDeclaredField("plugin");
        field.setAccessible(true);
        field.set(owner, plugin);
    }

    private Object ask(int config, Object plugin, Method method, Object[] arguments) throws Throwable {
        boolean accepts = method.getName().equals("acceptTargets");
        if (accepts) for (int i = 0; i < arguments.length; i++) {
            @SuppressWarnings("unchecked") Set<String> targets = (Set<String>) arguments[i];
            arguments[i] = new Targets(targets);
        }
        Object answer;
        try {
            answer = method.invoke(plugin, arguments);
        } catch (InvocationTargetException failure) {
            unrepeatable = true;
            throw failure.getCause();
        }
        switch (method.getName()) {
            case "shouldApplyMixin": asked.add(new Object[]{config, APPLIES, arguments[0], arguments[1], answer}); break;
            case "getMixins": asked.add(new Object[]{config, BRINGS, answer == null ? null : new ArrayList<Object>((List<?>) answer)}); break;
            case "acceptTargets":
                for (Object targets : arguments) unrepeatable |= ((Targets) targets).read;
                asked.add(new Object[]{config, ACCEPTS});
                break;
            default: break;
        }
        return answer;
    }

    /** Gives the plugins back. Empty if Play cannot repeat what happened. */
    byte[] answers() throws ReflectiveOperationException {
        for (Map.Entry<Object, Object> own : replaced.entrySet()) {
            // Something else took this place, so it could have changed any answer.
            unrepeatable |= !Proxy.isProxyClass(Decisions.field(own.getKey(), "plugin").getClass());
            set(own.getKey(), own.getValue());
        }
        if (unrepeatable || configs.isEmpty()) return new byte[0];
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (DataOutputStream out = new DataOutputStream(bytes)) {
            texts(out, Decisions.transformers);
            texts(out, names(configs));
            out.writeInt(asked.size());
            for (Object[] question : asked) {
                out.writeInt((int) question[0]);
                out.writeByte((int) question[1]);
                if ((int) question[1] == APPLIES) {
                    out.writeUTF((String) question[2]);
                    out.writeUTF((String) question[3]);
                    out.writeBoolean((boolean) question[4]);
                } else if ((int) question[1] == BRINGS) {
                    out.writeBoolean(question[2] != null);
                    if (question[2] != null) texts(out, (List<?>) question[2]);
                }
            }
        } catch (IOException impossible) {
            throw new UncheckedIOException(impossible);
        }
        return bytes.toByteArray();
    }

    private static List<String> names(List<?> configs) throws ReflectiveOperationException {
        List<String> names = new ArrayList<>();
        for (Object config : configs) {
            Object plugin = Decisions.field(owner(config), "plugin");
            names.add(config + " " + (plugin == null ? "" : plugin.getClass().getName()));
        }
        return names;
    }

    private static void texts(DataOutputStream out, List<?> texts) throws IOException {
        out.writeInt(texts.size());
        for (Object text : texts) out.writeUTF((String) text);
    }

    private static List<String> texts(DataInputStream in) throws IOException {
        List<String> texts = new ArrayList<>();
        for (int i = in.readInt(); i > 0; i--) texts.add(in.readUTF());
        return texts;
    }

    /** Whether every plugin still answers as it did. Mixin then stays ready to read its classes, should a class need one. */
    static boolean repeat(Object environment, Object processor, byte[] answers) throws ReflectiveOperationException {
        return answers.length > 0 && locked(environment, processor, () -> {
            List<?> selected = select(environment, processor);
            if (selected == null) return false;
            // A plugin can be what replaces its mod.
            boolean same = same(selected, processor, answers) && Brought.same();
            if (!same) read(environment, processor);
            return same;
        });
    }

    private static boolean same(List<?> selected, Object processor, byte[] answers) throws ReflectiveOperationException {
        try (DataInputStream in = new DataInputStream(new ByteArrayInputStream(answers))) {
            if (!texts(in).equals(Decisions.transformers) || !texts(in).equals(names(selected))) return false;
            Class<?> type = Class.forName(INTERFACE, false, processor.getClass().getClassLoader());
            Method applies = type.getMethod("shouldApplyMixin", String.class, String.class), brings = type.getMethod("getMixins"), accepts = type.getMethod("acceptTargets", Set.class, Set.class);
            List<Answers> plugins = new ArrayList<>();
            for (Object config : selected) plugins.add(new Answers(owner(config)));
            for (int i = in.readInt(); i > 0; i--) {
                Answers plugin = plugins.get(in.readInt());
                switch (in.readByte()) {
                    case APPLIES:
                        if (!plugin.ask(applies, in.readUTF(), in.readUTF()).equals(in.readBoolean())) return false;
                        break;
                    case BRINGS:
                        if (!Objects.equals(plugin.ask(brings), in.readBoolean() ? texts(in) : null)) return false;
                        break;
                    default:
                        Targets mine = new Targets(new HashSet<>()), others = new Targets(new HashSet<>());
                        plugin.ask(accepts, mine, others);
                        if (mine.read || others.read) {
                            // Only Mixin can answer that one.
                            plugin.given.remove(accepts.getName());
                            return false;
                        }
                }
            }
            return true;
        } catch (IOException | InvocationTargetException unknown) {
            return false;
        }
    }
}
