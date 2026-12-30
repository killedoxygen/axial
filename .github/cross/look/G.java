package look;

import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/** The running game under the names of Mojang, whatever its loader calls things. */
final class G {
    static ClassLoader loader;
    private static final Map<String, String> classes = new HashMap<>();
    private static final Map<String, List<String[]>> members = new HashMap<>();
    private static final Map<String, Field> fields = new HashMap<>();
    private static final Map<String, List<Method>> methods = new HashMap<>();

    static void read(String file) throws Exception {
        String own = null;
        for (String line : Files.readAllLines(Paths.get(file), StandardCharsets.UTF_8)) {
            String[] row = line.split("\t", -1);
            if (row[0].equals("C")) {
                own = row[1].substring(row[1].lastIndexOf('.') + 1);
                classes.put(own, row[2]);
            } else members.computeIfAbsent(own + "." + row[1], k -> new ArrayList<>()).add(row);
        }
    }

    /** The game runs in the thread that its entry point renamed. Before 1.13 it had another name. */
    static boolean find() throws Exception {
        for (Thread t : Thread.getAllStackTraces().keySet()) {
            if (!t.getName().equals("Render thread") && !t.getName().equals("Client thread")) continue;
            loader = t.getContextClassLoader();
            return loader != null;
        }
        return false;
    }

    static boolean has(String name) { return classes.containsKey(name) || members.containsKey(name); }

    /** What the running game calls a member. */
    static String name(String member) {
        String[] row = members.get(member).get(0);
        return row[row.length - 1];
    }

    static Class<?> c(String name) throws Exception {
        String found = classes.get(name);
        if (found == null && name.indexOf('.') < 0) throw new NoSuchElementException(name);
        return Class.forName(found == null ? name : found, false, loader);
    }

    static boolean is(Object value, String name) throws Exception { return value != null && has(name) && c(name).isInstance(value); }

    static synchronized Field f(String name) throws Exception {
        Field field = fields.get(name);
        if (field != null) return field;
        for (String[] row : members.getOrDefault(name, Collections.emptyList())) if (row[0].equals("F")) {
            field = c(name.substring(0, name.lastIndexOf('.'))).getDeclaredField(row[2]);
            field.setAccessible(true);
            fields.put(name, field);
            return field;
        }
        throw new NoSuchElementException(name);
    }

    static Object get(Object on, String name) throws Exception { return f(name).get(on); }

    private static final Map<Class<?>, Class<?>> BOXES = new HashMap<>();
    static {
        BOXES.put(int.class, Integer.class); BOXES.put(boolean.class, Boolean.class); BOXES.put(float.class, Float.class); BOXES.put(double.class, Double.class);
        BOXES.put(long.class, Long.class); BOXES.put(short.class, Short.class); BOXES.put(byte.class, Byte.class); BOXES.put(char.class, Character.class);
    }

    static synchronized Method m(String name, Object... args) throws Exception {
        List<Method> all = methods.get(name);
        if (all == null) {
            all = new ArrayList<>();
            Class<?> owner = c(name.substring(0, name.lastIndexOf('.')));
            for (String[] row : members.getOrDefault(name, Collections.emptyList())) if (row[0].equals("M"))
                for (Method method : owner.getDeclaredMethods()) {
                    if (!method.getName().equals(row[4]) || !names(method).equals(row[2]) || all.contains(method)) continue;
                    method.setAccessible(true);
                    if (method.isBridge()) all.add(method);
                    else all.add(0, method);
                }
            methods.put(name, all);
        }
        for (Method method : all) {
            Class<?>[] types = method.getParameterTypes();
            boolean fits = types.length == args.length;
            for (int i = 0; fits && i < types.length; i++) fits = args[i] == null ? !types[i].isPrimitive() : BOXES.getOrDefault(types[i], types[i]).isInstance(args[i]);
            if (fits) return method;
        }
        throw new NoSuchElementException(name + "/" + args.length + " of " + all);
    }

    private static String names(Method method) {
        StringJoiner names = new StringJoiner(",");
        for (Class<?> type : method.getParameterTypes()) {
            String dims = "";
            for (; type.isArray(); type = type.getComponentType()) dims += "[]";
            names.add(type.getName() + dims);
        }
        return names.toString();
    }

    static Object call(Object on, String name, Object... args) throws Exception {
        try { return m(name, args).invoke(on, args); }
        catch (InvocationTargetException failed) { throw failed.getCause() instanceof Exception ? (Exception) failed.getCause() : failed; }
    }

    /** The first of these that this version has. */
    static Object any(Object on, String... names) throws Exception {
        for (String name : names) {
            for (String[] row : members.getOrDefault(name, Collections.emptyList())) {
                if (row[0].equals("F")) return get(on, name);
                if (row[2].isEmpty()) return call(on, name);
            }
        }
        throw new NoSuchElementException(String.join(" ", names));
    }
}
