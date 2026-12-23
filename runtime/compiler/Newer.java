package axial;

import java.io.*;
import java.net.URI;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;
import org.objectweb.asm.*;

/** Whether mods that were made for the Java of an old release also run on a newer one. */
final class Newer {
    private static final int MAX_DEPTH = 4;
    private static final long MAX_BYTES = 2L << 30;
    private final Java old, current;
    private long read;

    private Newer(Java old, Java current) {
        this.old = old;
        this.current = current;
    }

    /** Refuses at the first doubt. The mods then keep the Java that they were made for. */
    static void check(Path old, Path current, Path mods) throws IOException {
        try (var before = new Java(old); var after = new Java(current)) {
            var check = new Newer(before, after);
            if (!Files.isDirectory(mods)) return;
            try (var files = Files.walk(mods)) {
                for (var file : (Iterable<Path>) files.filter(Files::isRegularFile)::iterator)
                    if (file.toString().endsWith(".jar")) try (var source = Files.newInputStream(file)) {
                        check.archive(source, file.getFileName().toString(), 0);
                    }
            }
        }
    }

    private static IOException refusal(String where, String what) {
        System.err.println(where + " uses " + what);
        return new IOException("NEEDS_OLD_JAVA");
    }

    private void archive(InputStream source, String name, int depth) throws IOException {
        var zip = new ZipInputStream(new BufferedInputStream(source));
        for (ZipEntry entry; (entry = zip.getNextEntry()) != null;) {
            String path = entry.getName();
            boolean nested = path.endsWith(".jar");
            if (!nested && !path.endsWith(".class") || path.startsWith("META-INF/versions/")) continue;
            byte[] bytes = zip.readAllBytes();
            if ((read += bytes.length) > MAX_BYTES || nested && depth == MAX_DEPTH) throw new IOException("ARCHIVE_LIMIT");
            if (nested) archive(new ByteArrayInputStream(bytes), name + '!' + path, depth + 1);
            else type(new ClassReader(bytes), name);
        }
    }

    private void type(ClassReader reader, String where) throws IOException {
        var buffer = new char[reader.getMaxStringLength()];
        var owners = new HashSet<String>();
        var texts = new HashSet<String>();
        where += ' ' + reader.getClassName();
        for (int i = 1; i < reader.getItemCount(); i++) {
            int offset = reader.getItem(i);
            if (offset == 0) continue;
            switch (reader.readByte(offset - 1)) {
                case 7 -> owners.add(reader.readUTF8(offset, buffer));
                case 8 -> texts.add(reader.readUTF8(offset, buffer));
                case 9, 10, 11 -> {
                    int member = reader.getItem(reader.readUnsignedShort(offset + 2));
                    String owner = reader.readClass(offset, buffer), name = reader.readUTF8(member, buffer), desc = reader.readUTF8(member + 2, buffer);
                    if (old.resolves(owner, name, desc) && !current.resolves(owner, name, desc)) throw refusal(where, owner + '.' + name + desc);
                }
                default -> {}
            }
        }
        for (String owner : owners) if (old.has(owner) && !current.has(owner)) throw refusal(where, owner);
        for (String text : texts) {
            String name = text.replace('.', '/');
            if (old.has(name) && !current.has(name)) throw refusal(where, text);
        }
        // These exist on both, but no longer do what such code expects.
        if (owners.contains("java/lang/reflect/Field") && texts.contains("modifiers")) throw refusal(where, "Field.modifiers");
        if (owners.contains("java/net/URLClassLoader") && texts.contains("addURL")) throw refusal(where, "URLClassLoader.addURL");
        if (owners.contains("javax/script/ScriptEngineManager")) throw refusal(where, "javax.script");
    }

    /** The classes of one platform and their members. */
    private static final class Java implements Closeable {
        private record Type(String parent, List<String> interfaces, Set<String> members) {}

        private final List<FileSystem> sources = new ArrayList<>();
        private final Map<String, Path> files = new HashMap<>();
        private final Map<String, Type> types = new HashMap<>();

        Java(Path home) throws IOException {
            if (Files.isRegularFile(home.resolve("lib/rt.jar"))) {
                for (var folder : List.of(home.resolve("lib"), home.resolve("lib/ext"))) try (var jars = Files.newDirectoryStream(folder, "*.jar")) {
                    for (var jar : jars) index(FileSystems.newFileSystem(jar), "/", 0);
                }
            } else index(FileSystems.newFileSystem(URI.create("jrt:/"), Map.of("java.home", home.toString())), "/modules", 1);
        }

        private void index(FileSystem source, String root, int skipped) throws IOException {
            sources.add(source);
            Path top = source.getPath(root);
            try (var all = Files.walk(top)) {
                for (var file : (Iterable<Path>) all::iterator) {
                    var path = top.relativize(file);
                    if (path.getNameCount() <= skipped || !path.toString().endsWith(".class")) continue;
                    String name = path.subpath(skipped, path.getNameCount()).toString();
                    files.putIfAbsent(name.substring(0, name.length() - 6), file);
                }
            }
        }

        boolean has(String name) { return files.containsKey(name); }

        boolean resolves(String owner, String name, String desc) throws IOException {
            var type = type(owner);
            if (type == null) return false;
            // The VM accepts any descriptor for these.
            if (owner.equals("java/lang/invoke/MethodHandle") || owner.equals("java/lang/invoke/VarHandle")) return true;
            if (type.members.contains(name + ' ' + desc) || type.parent != null && resolves(type.parent, name, desc)) return true;
            for (String parent : type.interfaces) if (resolves(parent, name, desc)) return true;
            return false;
        }

        private Type type(String name) throws IOException {
            var known = types.get(name);
            var file = files.get(name);
            if (known != null || file == null) return known;
            var members = new HashSet<String>();
            var reader = new ClassReader(Files.readAllBytes(file));
            reader.accept(new ClassVisitor(Opcodes.ASM9) {
                @Override public FieldVisitor visitField(int access, String field, String desc, String signature, Object value) {
                    members.add(field + ' ' + desc);
                    return null;
                }
                @Override public MethodVisitor visitMethod(int access, String method, String desc, String signature, String[] exceptions) {
                    members.add(method + ' ' + desc);
                    return null;
                }
            }, ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            var type = new Type(reader.getSuperName(), List.of(reader.getInterfaces()), members);
            types.put(name, type);
            return type;
        }

        @Override public void close() throws IOException { for (var source : sources) source.close(); }
    }
}
