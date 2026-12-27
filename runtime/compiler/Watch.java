package axial;

import java.io.*;
import java.net.URI;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;
import org.objectweb.asm.*;

import static java.nio.file.StandardOpenOption.CREATE_NEW;
import static org.objectweb.asm.Opcodes.*;

/** Classes of one platform, changed for the run that links a launch. They report each path before they look at it, and nothing in them is random. */
final class Watch {
    private static final String END = "axial/watch/End", LOOKUPS = "axial/watch/Lookups", SEQUENCE = "axial/watch/Sequence", IDENTIFIER = "java/util/UUID", TEXT = "Ljava/lang/String;", PATH = "Ljava/nio/file/Path;";

    /** Where a class keeps the path: in its own field, or in the first argument. */
    private record Hook(String owner, boolean own, String path, Set<String> checks, Set<String> reads, Set<String> lists) {}

    private static final List<Hook> FILES = List.of(
        new Hook("java/io/File", true, "", Set.of("canRead", "canWrite", "canExecute", "exists", "isDirectory", "isFile", "isHidden"), Set.of("lastModified", "length"), Set.of("list", "normalizedList")),
        new Hook("java/io/FileInputStream", false, TEXT, Set.of(), Set.of("open"), Set.of()),
        new Hook("java/io/RandomAccessFile", false, TEXT, Set.of(), Set.of("open"), Set.of()));
    private static final List<Hook> POSIX = List.of(
        new Hook("sun/nio/fs/UnixNativeDispatcher", false, "Lsun/nio/fs/UnixPath;", Set.of("access", "exists"), Set.of("open", "stat", "stat2", "lstat"), Set.of()),
        new Hook("sun/nio/fs/UnixFileSystemProvider", false, PATH, Set.of(), Set.of(), Set.of("newDirectoryStream")));
    private static final List<Hook> WINDOWS = List.of(
        new Hook("sun/nio/fs/WindowsNativeDispatcher", false, TEXT, Set.of(), Set.of("CreateFile", "GetFileAttributes", "GetFileAttributesEx"), Set.of()),
        new Hook("sun/nio/fs/WindowsFileSystemProvider", false, PATH, Set.of(), Set.of(), Set.of("newDirectoryStream")));

    /** Calls to the system that open a file, and who reads their second argument. */
    private static final Map<String, String> OPENS = Map.of("open", "open", "CreateFile", "create");

    static void write(Path home, Path output) throws IOException {
        Path runtime = home.resolve("lib/rt.jar");
        boolean old = Files.isRegularFile(runtime);
        try (var platform = old ? FileSystems.newFileSystem(runtime) : FileSystems.newFileSystem(URI.create("jrt:/"), Map.of("java.home", home.toString()));
             var zip = new ZipOutputStream(new BufferedOutputStream(Files.newOutputStream(output, CREATE_NEW)))) {
            Path classes = platform.getPath(old ? "/" : "/modules/java.base");
            var hooks = new ArrayList<>(FILES);
            hooks.addAll(Files.exists(classes.resolve(POSIX.get(0).owner + ".class")) ? POSIX : WINDOWS);
            for (var hook : hooks) Delivery.write(zip, hook.owner + ".class", apply(hook, Files.readAllBytes(classes.resolve(hook.owner + ".class"))), false);
            Delivery.write(zip, IDENTIFIER + ".class", sequence(Files.readAllBytes(classes.resolve(IDENTIFIER + ".class"))), false);
            for (var name : List.of(END, LOOKUPS, SEQUENCE)) try (var own = Watch.class.getResourceAsStream("/" + name + ".class")) {
                Delivery.write(zip, name + ".class", own.readAllBytes(), false);
            }
        }
    }

    private static byte[] sequence(byte[] bytes) throws IOException {
        var reader = new ClassReader(bytes);
        var writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        boolean[] found = {false};
        reader.accept(new ClassVisitor(ASM9, writer) {
            @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] exceptions) {
                var method = super.visitMethod(access, name, desc, signature, exceptions);
                if (!name.equals("randomUUID")) return method;
                found[0] = true;
                method.visitCode();
                method.visitMethodInsn(INVOKESTATIC, SEQUENCE, "next", "()L" + IDENTIFIER + ";", false);
                method.visitInsn(ARETURN);
                method.visitMaxs(0, 0);
                method.visitEnd();
                return null;
            }
        }, 0);
        if (!found[0]) throw new IOException("UNKNOWN_PLATFORM");
        return writer.toByteArray();
    }

    private static byte[] apply(Hook hook, byte[] bytes) throws IOException {
        var reader = new ClassReader(bytes);
        var writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        var found = new HashSet<String>();
        reader.accept(new ClassVisitor(ASM9, writer) {
            @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] exceptions) {
                var method = super.visitMethod(access, name, desc, signature, exceptions);
                String report = hook.lists.contains(name) ? "list" : hook.reads.contains(name) ? "read" : hook.checks.contains(name) ? "check" : null;
                if ((access & (ACC_NATIVE | ACC_ABSTRACT)) != 0 || report == null
                    || !desc.startsWith(hook.own ? "()" : "(" + hook.path)) return method;
                found.add(name);
                return new MethodVisitor(ASM9, method) {
                    @Override public void visitCode() {
                        super.visitCode();
                        // The first argument of an instance method follows its owner.
                        visitVarInsn(ALOAD, hook.own || (access & ACC_STATIC) != 0 ? 0 : 1);
                        if (hook.own) visitFieldInsn(GETFIELD, hook.owner, "path", TEXT);
                        // Only the call to the system says what the file is opened for.
                        String open = (access & ACC_STATIC) != 0 ? OPENS.get(name) : null;
                        if (open != null) visitVarInsn(ILOAD, 1);
                        visitMethodInsn(INVOKESTATIC, LOOKUPS, open != null ? open : report, open != null ? "(Ljava/lang/Object;I)V" : "(Ljava/lang/Object;)V", false);
                    }
                };
            }
        }, 0);
        // A platform that looks elsewhere would leave the record incomplete.
        for (var names : List.of(hook.checks, hook.reads, hook.lists)) if (!names.isEmpty() && Collections.disjoint(names, found)) throw new IOException("UNKNOWN_PLATFORM");
        return writer.toByteArray();
    }
}
