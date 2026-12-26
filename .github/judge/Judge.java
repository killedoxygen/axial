package axial;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;
import org.objectweb.asm.ClassReader;

/** Asks Axial's own judge of transformers about one mod after the other: which would lead a whole game to the ordinary start? */
public final class Judge {
    public static void main(String[] args) throws Exception {
        boolean services = Boolean.parseBoolean(args[0]);
        try (var files = Files.newDirectoryStream(Path.of(args[1]), "*.jar")) { for (Path file : files) mod(file, services); }
    }

    private static void read(InputStream in, Map<String, byte[]> classes) throws IOException {
        var zip = new ZipInputStream(in);
        for (ZipEntry entry; (entry = zip.getNextEntry()) != null;) {
            byte[] bytes = zip.readAllBytes();
            if (entry.getName().endsWith(".jar")) read(new ByteArrayInputStream(bytes), classes);
            else if (entry.getName().endsWith(".class") && !entry.getName().startsWith("META-INF")) try { classes.putIfAbsent(new ClassReader(bytes).getClassName(), bytes); } catch (RuntimeException broken) { /* No class of this Java. */ }
        }
    }

    private static void mod(Path file, boolean services) {
        try {
            var classes = new HashMap<String, byte[]>();
            var children = new HashMap<String, Set<String>>();
            try (var in = Files.newInputStream(file)) { read(in, classes); }
            classes.forEach((name, bytes) -> {
                var reader = new ClassReader(bytes);
                for (String parent : reader.getInterfaces()) children.computeIfAbsent(parent, key -> new HashSet<>()).add(name);
                if (reader.getSuperName() != null && !reader.getSuperName().equals("java/lang/Object")) children.computeIfAbsent(reader.getSuperName(), key -> new HashSet<>()).add(name);
            });
            var named = new ArrayDeque<>(children.getOrDefault("net/minecraft/launchwrapper/IClassTransformer", Set.of()));
            var all = new TreeSet<String>();
            for (String name; (name = named.poll()) != null;) if (all.add(name)) named.addAll(children.getOrDefault(name, Set.of()));
            var hooks = new Hooks(classes, children, Set.of());
            for (String name : hooks.transformers(all, services)) {
                if (!classes.containsKey(name)) continue;
                var beyond = hooks.beyond(name);
                System.out.println(file.getFileName() + "\t" + name + "\t" + (beyond.isEmpty() ? "fine" : "ORDINARY " + beyond));
            }
        } catch (Throwable failure) {
            System.out.println(file.getFileName() + "\t?\t" + failure);
        }
    }
}
