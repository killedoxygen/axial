import java.io.*;
import java.lang.instrument.Instrumentation;
import java.lang.ref.Reference;
import java.lang.reflect.*;
import java.util.*;
import java.util.concurrent.atomic.AtomicReference;
import java.util.zip.GZIPOutputStream;

/** Writes down what the classes of a running game have collected: every static field, and what lies within a few steps of it. It knows no names of the game, so it works for every version and every mod. A second look can follow a little later, then the game is ended. */
public final class Kept {
    private static final int STEPS = 6, WIDE = 50000, SAID = 200000;
    private static Instrumentation inst;
    private static Object unsafe;
    private static Method asleep, moduleOf, redefine, named;
    private static final Map<String, Map<String, int[]>> rows = new HashMap<>();
    private static final Map<Object, Boolean> seen = new IdentityHashMap<>();
    private static final Set<String> opened = new HashSet<>();
    private static final Map<Class<?>, Field[]> fields = new HashMap<>();
    private static final Map<Class<?>, Boolean> values = new HashMap<>();
    private static final ArrayDeque<Object[]> next = new ArrayDeque<>();
    private static int broke;

    public static void agentmain(String file, Instrumentation own) throws Throwable {
        long began = System.nanoTime();
        inst = own;
        forget();
        boolean modules = true;
        try { moduleOf = Class.class.getMethod("getModule"); } catch (NoSuchMethodException old) { modules = false; }
        if (modules) {
            named = moduleOf.getReturnType().getMethod("isNamed");
            redefine = Instrumentation.class.getMethod("redefineModule", moduleOf.getReturnType(), Set.class, Map.class, Map.class, Set.class, Map.class);
        }
        Class<?> type = Class.forName(modules ? "jdk.internal.misc.Unsafe" : "sun.misc.Unsafe");
        open(type);
        Field one = type.getDeclaredField("theUnsafe");
        one.setAccessible(true);
        unsafe = one.get(null);
        asleep = type.getMethod("shouldBeInitialized", Class.class);
        asleep.setAccessible(true);

        List<Class<?>> all = new ArrayList<>();
        for (Class<?> c : inst.getAllLoadedClasses()) if (!c.isArray() && !c.isPrimitive() && !foreign(c.getName())) all.add(c);
        all.sort(Comparator.comparing(Class::getName));
        // A class that is read here for the first time has to load as it does for the game's own threads.
        ClassLoader mine = Thread.currentThread().getContextClassLoader();
        for (Class<?> c : all) if (c.getName().startsWith("net.minecraft.") && c.getClassLoader() != null) { Thread.currentThread().setContextClassLoader(c.getClassLoader()); break; }
        int awake = 0;
        for (Class<?> c : all) try {
            say("#loaded", c.getName());
            if ((boolean) asleep.invoke(unsafe, c)) continue;
            say("#ready", c.getName());
            awake++;
            Field[] own_ = c.getDeclaredFields();
            open(c);
            for (Field f : own_) if (Modifier.isStatic(f.getModifiers())) try {
                f.setAccessible(true);
                note(c.getName() + "." + f.getName(), f.get(null), 1);
            } catch (Throwable t) { broke++; }
        } catch (Throwable t) { broke++; }
        int went = 0;
        boolean cut = false;
        for (Object[] at; (at = next.poll()) != null; went++) {
            if ((went & 1023) == 0 && System.nanoTime() - began > 100_000_000_000L) { cut = true; break; }
            int step = (int) at[1];
            Object on = at[0];
            try {
                for (Field f : fields(on.getClass())) note(f.getDeclaringClass().getName() + "." + f.getName(), f.get(on), step + 1);
            } catch (Throwable t) { broke++; }
        }
        say("#run", "classes " + all.size() + ", ready " + awake + ", objects " + went + ", broke " + broke + ", cut " + cut + ", ms " + (System.nanoTime() - began) / 1000000);
        try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(file), 1 << 16), "UTF-8"))) {
            for (Map.Entry<String, Map<String, int[]>> row : rows.entrySet()) for (Map.Entry<String, int[]> said : row.getValue().entrySet())
                out.println(row.getKey() + "\t" + said.getKey() + "\t" + said.getValue()[0]);
        }
        forget();
        // This loads classes that the game itself has not asked for, so it comes last.
        if (!file.endsWith("linked.kept.gz")) members(all, file + ".has.gz");
        Thread.currentThread().setContextClassLoader(mine);
    }

    /** What each class consists of: the classes above it, its methods and its fields. A change by a mod that did not happen is missing here. */
    private static void members(List<Class<?>> all, String file) throws IOException {
        long began = System.nanoTime();
        try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(file), 1 << 16), "UTF-8"))) {
            for (int turn = 0; turn < 2; turn++) for (Class<?> c : all) {
                String n = c.getName();
                if ((n.startsWith("net.minecraft.") || n.startsWith("com.mojang.")) != (turn == 0) || n.contains("$$Lambda")) continue;
                if (System.nanoTime() - began > 60_000_000_000L) { out.println("#cut\t" + n); return; }
                StringBuilder one = new StringBuilder(n);
                try {
                    for (Class<?> i : c.getInterfaces()) one.append("\t<").append(i.getName());
                    for (Field f : c.getDeclaredFields()) one.append("\t.").append(f.getName());
                    for (Method m : c.getDeclaredMethods()) if (!m.getName().startsWith("lambda$")) one.append('\t').append(m.getName()).append('/').append(m.getParameterTypes().length);
                } catch (Throwable t) {
                    one.append("\t#broke");
                    StringBuilder why = new StringBuilder("#why\t" + n);
                    for (Throwable at = t; at != null && why.length() < 1500; at = at.getCause()) why.append("\t").append(at.toString().replace('\n', ' ').replace('\t', ' '));
                    out.println(why);
                }
                out.println(one);
            }
        }
    }

    /** The game can be read once more a little later. */
    private static void forget() {
        rows.clear();
        seen.clear();
        next.clear();
        broke = 0;
    }

    private static boolean foreign(String n) {
        return n.startsWith("java.") || n.startsWith("javax.") || n.startsWith("jdk.") || n.startsWith("sun.") || n.startsWith("com.sun.") || n.startsWith("org.lwjgl.") || n.startsWith("axial.") || n.startsWith("Kept")
            || n.startsWith("com.ibm.icu.") || n.startsWith("io.netty.") || n.startsWith("scala.") || n.startsWith("kotlin.") || n.startsWith("com.intellij.") || n.startsWith("org.apache.logging.");
    }

    /** Lets this class read the package of another one, also when that lies in a module. */
    private static void open(Class<?> c) throws Exception {
        if (redefine == null) return;
        Object module = moduleOf.invoke(c);
        String name = c.getName();
        int dot = name.lastIndexOf('.');
        if (dot < 0 || !(boolean) named.invoke(module) || !opened.add(System.identityHashCode(module) + name.substring(0, dot))) return;
        Map<String, Set<Object>> to = Collections.singletonMap(name.substring(0, dot), Collections.singleton(moduleOf.invoke(Kept.class)));
        redefine.invoke(inst, module, Collections.emptySet(), Collections.emptyMap(), to, Collections.emptySet(), Collections.emptyMap());
    }

    private static Field[] fields(Class<?> c) {
        Field[] known = fields.get(c);
        if (known != null) return known;
        List<Field> all = new ArrayList<>();
        for (Class<?> up = c; up != null && !foreign(up.getName()); up = up.getSuperclass()) try {
            open(up);
            for (Field f : up.getDeclaredFields()) if (!Modifier.isStatic(f.getModifiers()) && !f.getType().isPrimitive()) try { f.setAccessible(true); all.add(f); } catch (RuntimeException closed) { broke++; }
        } catch (Throwable t) { broke++; }
        fields.put(c, known = all.toArray(new Field[0]));
        return known;
    }

    private static void say(String key, String text) {
        Map<String, int[]> row = rows.computeIfAbsent(key, k -> new HashMap<>());
        int[] count = row.get(text);
        if (count == null) { if (row.size() >= SAID) text = "#more"; count = row.computeIfAbsent(text, k -> new int[1]); }
        count[0]++;
    }

    /** One value of a field. What it holds is said under the name of that field. */
    private static void note(String key, Object v, int step) {
        Object[] in = parts(v);
        say(key, in == null ? text(v, 0) : "#holder");
        if (v == null || in == null && (plain(v) || foreign(v.getClass().getName())) || seen.put(v, true) != null) return;
        if (in == null) { if (step < STEPS) next.add(new Object[]{v, step}); return; }
        if (in.length > 2000 && v instanceof Map) for (Object x : in) {
            Object[] pair = (Object[]) ((Object[]) x)[1];
            if (pair[0] != null && plain(pair[0])) within(text(pair[0], 0), pair[1], 0);
        }
        for (Object x : in) {
            Object[] deeper = x instanceof Object[] && ((Object[]) x).length == 2 && ((Object[]) x)[0] == PAIR ? (Object[]) ((Object[]) x)[1] : new Object[]{x};
            StringBuilder said = new StringBuilder();
            for (Object y : deeper) said.append(said.length() == 0 ? "" : " = ").append(parts(y) != null ? "#" + parts(y).length : text(y, 0));
            say(key + "[]", said.toString());
            if (step < STEPS && in.length <= WIDE) for (Object y : deeper) {
                if (y == null) continue;
                if (parts(y) != null) note(key + "[]", y, step + 1);
                else if (!plain(y) && !foreign(y.getClass().getName()) && seen.put(y, true) == null) next.add(new Object[]{y, step + 1});
            }
        }
    }

    /** How much a model of a mod holds, under the name of the model. One that was made before its mod was ready holds less. */
    private static void within(String name, Object model, int deep) {
        if (model == null || deep > 2 || plain(model) || foreign(model.getClass().getName()) || deep == 0 && model.getClass().getName().startsWith("net.minecraft.")) return;
        for (Field f : fields(model.getClass())) try {
            Object v = f.get(model);
            Object[] in = parts(v);
            if (in != null) say("#within " + f.getDeclaringClass().getName() + "." + f.getName(), name + " " + in.length);
            else if (v != model) within(name, v, deep + 1);
        } catch (Throwable t) { broke++; }
    }

    private static final Object PAIR = new Object();

    /** The parts of a collection, a map or an array. Only of the kinds whose reading changes nothing. */
    private static Object[] parts(Object v) {
        if (v == null) return null;
        if (v instanceof Object[]) return (Object[]) v;
        if (v instanceof AtomicReference) return new Object[]{((AtomicReference<?>) v).get()};
        if (v instanceof Reference) return new Object[]{((Reference<?>) v).get()};
        String n = v.getClass().getName();
        if (!n.startsWith("java.util.") && !n.startsWith("it.unimi.dsi.fastutil.") && !n.startsWith("com.google.common.collect.")) return null;
        for (int tries = 0; tries < 4; tries++) try {
            if (v instanceof Map) {
                List<Object> pairs = new ArrayList<>();
                for (Map.Entry<?, ?> e : ((Map<?, ?>) v).entrySet()) pairs.add(new Object[]{PAIR, new Object[]{e.getKey(), e.getValue()}});
                return pairs.toArray();
            }
            if (v instanceof Collection) return ((Collection<?>) v).toArray();
            return null;
        } catch (RuntimeException changed) { /* once more */ }
        broke++;
        return null;
    }

    private static boolean plain(Object v) { return v instanceof String || v instanceof Number || v instanceof Boolean || v instanceof Character || v instanceof Class || v instanceof Enum || value(v.getClass(), 0); }

    /** A name of the game, such as minecraft:stone, is an object with nothing but texts in it. */
    private static boolean value(Class<?> c, int deep) {
        Boolean known = values.get(c);
        if (known != null) return known;
        if (deep > 2 || foreign(c.getName()) || c.isArray() || c.isInterface()) return false;
        int texts = 0, others = 0;
        for (Class<?> up = c; up != null && up != Object.class; up = up.getSuperclass()) try {
            for (Field f : up.getDeclaredFields()) if (!Modifier.isStatic(f.getModifiers()) && !Modifier.isTransient(f.getModifiers()) && !f.getType().isPrimitive()) {
                if (f.getType() == String.class || value(f.getType(), deep + 1)) texts++; else others++;
            }
        } catch (Throwable t) { others++; }
        boolean is = texts > 0 && texts < 4 && others == 0;
        values.put(c, is);
        return is;
    }

    private static String text(Object v, int deep) {
        String t;
        if (v == null) return "null";
        if (v instanceof String) t = "\"" + v + "\"";
        else if (v instanceof Number && v.getClass().getName().startsWith("java.") || v instanceof Boolean || v instanceof Character) t = String.valueOf(v);
        else if (v instanceof Class) t = "class " + ((Class<?>) v).getName();
        else if (v instanceof Enum) t = ((Enum<?>) v).getDeclaringClass().getName() + "." + ((Enum<?>) v).name();
        else if (deep < 3 && value(v.getClass(), 0)) {
            StringBuilder all = new StringBuilder();
            for (Field f : fields(v.getClass())) if (!Modifier.isTransient(f.getModifiers())) try { all.append(all.length() == 0 ? "" : ":").append(f.getType() == String.class ? f.get(v) : text(f.get(v), deep + 1)); } catch (Throwable t2) { broke++; }
            t = all.toString();
        } else {
            t = v.getClass().getName();
            // The event buses know which method a handler belongs to.
            if ((t.startsWith("net.minecraftforge.") || t.startsWith("net.neoforged.") || t.startsWith("cpw.mods.")) && t.endsWith("EventHandler") || t.endsWith("EventListener")) try { t += " " + v; } catch (Throwable odd) { broke++; }
        }
        if (t.length() > 600) t = t.substring(0, 600);
        StringBuilder clean = null;
        for (int i = 0; i < t.length(); i++) if (t.charAt(i) < ' ') { if (clean == null) clean = new StringBuilder(t); clean.setCharAt(i, ' '); }
        return clean == null ? t : clean.toString();
    }
}
