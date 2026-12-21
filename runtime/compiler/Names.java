package axial;

import java.io.IOException;
import java.util.*;
import java.util.regex.Pattern;
import org.objectweb.asm.commons.Remapper;
import org.objectweb.asm.Opcodes;

/** A namespace edge translates owners and the entire descriptor in the same source namespace. */
final class Names {
    record Symbol(String owner, String name, String descriptor) {}
    private static final class Edge extends Remapper {
        final Map<String, String> classes = new HashMap<>();
        final Map<Symbol, String> members = new HashMap<>();
        Edge() { super(Opcodes.ASM9); }
        @Override public String map(String name) { return classes.getOrDefault(name, name); }
        void member(String owner, String from, String descriptor, String to) {
            unique(members, new Symbol(owner, from, descriptor), to);
        }
        String apply(Symbol key) {
            String name = members.get(key);
            if (name == null && !key.descriptor.startsWith("("))
                name = members.get(new Symbol(key.owner, key.name, ""));
            return name == null ? key.name : name;
        }
    }

    private final Edge official, runtime;
    private final boolean canonicalClasses;
    private Names(Edge official, Edge runtime, boolean canonicalClasses) {
        this.official = official;
        this.runtime = runtime;
        this.canonicalClasses = canonicalClasses;
    }

    static Names read(String namespace, String proguard, String secondary, Set<String> types) throws IOException {
        var pg = new Edge();
        var next = new Edge();
        if (namespace.equals("named")) return new Names(pg, next, false);
        if (proguard == null) throw new IOException("MISSING_OFFICIAL_MAPPINGS");
        proguard(pg, proguard);
        if (namespace.equals("official")) return new Names(pg, next, false);
        if (secondary == null) throw new IOException("MISSING_NAMESPACE_MAPPINGS");
        switch (namespace) {
            case "intermediary" -> tiny(next, secondary);
            case "srg" -> srg(next, secondary);
            default -> throw new IOException("INVALID_NAMESPACE");
        }
        // Forge's joined.tsrg can supply numeric member names while its patched JAR
        // uses Mojang class names. Resolve that edge once for every descriptor.
        boolean named = namespace.equals("srg") && pg.classes.keySet().stream().anyMatch(name ->
            types.contains(name) && next.map(pg.map(name)).startsWith("net/minecraft/src/C_"));
        return new Names(pg, next, named);
    }

    boolean needsIntermediary(Set<String> types) {
        String main = "net/minecraft/client/Minecraft";
        return types.contains(official.map(main)) && !types.contains(type(main));
    }

    String type(String name) { return canonicalClasses ? name : runtime.map(official.map(name)); }

    void bind(String logical, String actual) {
        unique(official.classes, logical, actual);
    }

    void bind(String owner, String name, String descriptor, String actual) {
        official.member(owner, name, descriptor, actual);
    }

    String descriptor(String desc) {
        if (canonicalClasses) return desc;
        return translate(runtime, translate(official, desc));
    }

    Symbol symbol(String owner, String name, String descriptor) {
        String obf = official.apply(new Symbol(owner, name, descriptor));
        String target = runtime.apply(new Symbol(official.map(owner), obf, translate(official, descriptor)));
        return new Symbol(type(owner), target, descriptor(descriptor));
    }

    private static String translate(Edge edge, String desc) {
        return desc.startsWith("(") ? edge.mapMethodDesc(desc) : edge.mapDesc(desc);
    }

    private static <K> void unique(Map<K, String> map, K key, String value) {
        String old = map.putIfAbsent(key, value);
        if (old != null && !old.equals(value)) throw new IllegalArgumentException("AMBIGUOUS_MAPPING");
    }

    private static String descriptorOf(String java) {
        if (java.endsWith("[]")) return "[" + descriptorOf(java.substring(0, java.length() - 2));
        return switch (java) {
            case "void" -> "V"; case "boolean" -> "Z"; case "byte" -> "B";
            case "char" -> "C"; case "short" -> "S"; case "int" -> "I";
            case "long" -> "J"; case "float" -> "F"; case "double" -> "D";
            default -> "L" + java.replace('.', '/') + ";";
        };
    }

    private static final Pattern LOCATION = Pattern.compile("^\\d+:\\d+:");
    private static void proguard(Edge edge, String text) {
        String owner = null;
        for (String line : (Iterable<String>) text.lines()::iterator) {
            if (line.isBlank() || line.stripLeading().startsWith("#")) continue;
            int arrow = line.lastIndexOf(" -> ");
            String target = line.substring(arrow + 4);
            if (line.endsWith(":")) {
                owner = line.substring(0, arrow).replace('.', '/');
                unique(edge.classes, owner, target.substring(0, target.length()-1).replace('.', '/'));
                continue;
            }
            String left = LOCATION.matcher(line.substring(0, arrow).strip()).replaceFirst("");
            int space = left.indexOf(' ');
            String result = descriptorOf(left.substring(0, space));
            String signature = left.substring(space + 1);
            int open = signature.indexOf('(');
            if (open < 0) edge.member(owner, signature, result, target);
            else {
                String args = signature.substring(open + 1, signature.indexOf(')'));
                StringBuilder desc = new StringBuilder("(");
                if (!args.isEmpty()) for (String param : args.split(",")) desc.append(descriptorOf(param));
                edge.member(owner, signature.substring(0, open), desc.append(')').append(result).toString(), target);
            }
        }
    }

    private static void tiny(Edge edge, String text) {
        var lines = text.lines().iterator();
        var header = Arrays.asList(lines.next().split("\t"));
        boolean v1 = header.get(0).equals("v1");
        int first = v1 ? 1 : 3;
        int offset = header.indexOf("intermediary") - first;
        if ((!v1 && !header.subList(0, 3).equals(List.of("tiny", "2", "0")))
            || !header.get(first).equals("official") || offset < 1)
            throw new IllegalArgumentException("TINY_NAMESPACE");
        String owner = null;
        while (lines.hasNext()) {
            String[] row = lines.next().split("\t", -1);
            if (row[0].equals(v1 ? "CLASS" : "c")) {
                owner = row[1];
                unique(edge.classes, owner, row[1 + offset]);
            } else if (v1 && (row[0].equals("METHOD") || row[0].equals("FIELD"))) {
                edge.member(row[1], row[3], row[2], row[3 + offset]);
            } else if (!v1 && row.length > 1 && row[0].isEmpty() && (row[1].equals("m") || row[1].equals("f"))) {
                edge.member(Objects.requireNonNull(owner), row[3], row[2], row[3 + offset]);
            }
        }
    }

    private static void srg(Edge edge, String text) {
        String owner = null;
        for (String line : (Iterable<String>) text.lines()::iterator) {
            if (line.isBlank() || line.startsWith("#") || line.startsWith("tsrg2 ")
                || line.startsWith("PK:") || line.startsWith("\t\t")) continue;
            String[] p = line.strip().split("\\s+");
            switch (p[0]) {
                case "CL:" -> unique(edge.classes, p[1], p[2]);
                case "FD:", "MD:" -> {
                    int split = p[1].lastIndexOf('/');
                    boolean method = p[0].equals("MD:");
                    String to = p[method ? 3 : 2];
                    edge.member(p[1].substring(0, split), p[1].substring(split + 1), method ? p[2] : "",
                                to.substring(to.lastIndexOf('/') + 1));
                }
                default -> {
                    if (!line.startsWith("\t")) {
                        owner = p[0];
                        unique(edge.classes, owner, p[1]);
                    } else if (p[1].startsWith("(")) edge.member(owner, p[0], p[1], p[2]);
                    else edge.member(owner, p[0], "", p[1]);
                }
            }
        }
    }
}
