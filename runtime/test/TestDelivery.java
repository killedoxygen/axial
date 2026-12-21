package axial;

import axial.runtime.PackArchive;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.jar.*;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;

import static org.objectweb.asm.Opcodes.*;

/** Select, edit, define and package archive owners from generated clients. */
final class TestDelivery {
    private static class Fixture {
        private ZipFile pack;

        public InputStream open(File file, String name) throws IOException {
            pack = new ZipFile(file);
            return pack.getInputStream(pack.getEntry(name));
        }

        public void close() throws IOException { pack.close(); }
    }

    private static byte[] fixture(String name, int version) throws IOException {
        var out = new ClassWriter(0);
        String original = Type.getInternalName(Fixture.class);
        try (var source = Fixture.class.getResourceAsStream("/" + original + ".class")) {
            new ClassReader(source).accept(new ClassRemapper(out, new Remapper(ASM9) {
                @Override public String map(String type) { return type.equals(original) ? name : type; }
            }) {
                @Override public void visit(int v, int access, String n, String sig, String parent, String[] interfaces) {
                    super.visit(version, ACC_PUBLIC | ACC_SUPER, n, sig, parent, interfaces);
                }
                @Override public void visitNestHost(String host) {}
                @Override public void visitInnerClass(String name, String outer, String inner, int flags) {}
                @Override public void visitEnd() {
                    if (version == V1_5) subroutine(cv);
                    super.visitEnd();
                }
            }, 0);
        }
        return out.toByteArray();
    }

    // Clients before Java 6 still hold finally blocks as subroutines.
    private static void subroutine(ClassVisitor type) {
        var method = type.visitMethod(ACC_PUBLIC | ACC_STATIC, "legacy", "()V", null, null);
        var body = new Label();
        method.visitJumpInsn(JSR, body);
        method.visitInsn(RETURN);
        method.visitLabel(body);
        method.visitVarInsn(ASTORE, 0);
        method.visitVarInsn(RET, 0);
        method.visitMaxs(1, 1);
    }

    private static void write(JarOutputStream jar, String name, byte[] bytes) throws IOException {
        jar.putNextEntry(new JarEntry(name));
        jar.write(bytes);
        jar.closeEntry();
    }

    private static byte[] compose(Path root, int version, boolean duplicate, String... markers) throws Exception {
        Path path = root.resolve("fixture.jar");
        var manifest = new Manifest();
        manifest.getMainAttributes().put(Attributes.Name.MANIFEST_VERSION, "1.0");
        try (var jar = new JarOutputStream(Files.newOutputStream(path), manifest)) {
            for (String marker : markers) write(jar, "META-INF/" + marker, new byte[0]);
            String main = "net/minecraft/client/main/Main";
            var entry = new ClassWriter(0);
            entry.visit(version, ACC_PUBLIC, main, null, "java/lang/Object", null);
            write(jar, main + ".class", entry.toByteArray());
            write(jar, "game/Resources.class", fixture("game/Resources", version));
            if (duplicate) write(jar, "game/Other.class", fixture("game/Other", version));
        }
        return deliver(path, version, duplicate);
    }

    private static byte[] deliver(Path path, int version, boolean duplicate) throws Exception {
        var file = new Inputs.FileSpec(path.toString(), Inputs.digest(Files.readAllBytes(path)));
        var request = new Inputs.Request(8, "named", file, List.of(), List.of(), null, null);
        var inputs = new Inputs(path.getParent(), request);
        var result = Compiler.run(inputs, Families.ALL, true, Map.of());
        // Each archive owner is independent. One capability still owns them all.
        assert result.manifest().emitted().entrySet().stream().filter(e -> e.getValue().owner().equals("archive_index"))
            .map(Map.Entry::getKey).toList().equals(duplicate ? List.of("game/Other", "game/Resources") : List.of("game/Resources"));
        var output = result.classes().get("game/Resources");
        assert new ClassReader(output).readInt(4) == version;
        assert new ClassReader(result.classes().get("axial/runtime/PackArchive")).readInt(4) == V1_8;
        new ClassLoader() {
            void verify() { defineClass(null, output, 0, output.length).getDeclaredMethods(); }
        }.verify();
        return Delivery.compose(request, inputs, result, new Lambdas(inputs, result.classes()));
    }

    private static void tool(Path root, String tool, String... args) throws Exception {
        String exe = File.separatorChar == '\\' ? tool + ".exe" : tool;
        var command = new ArrayList<>(List.of(Path.of(System.getProperty("java.home"), "bin", exe).toString(),
            "-keystore", "fixture.p12", "-storepass:env", "TEST_STORE_PASSWORD"));
        command.addAll(List.of(args));
        var process = new ProcessBuilder(command).directory(root.toFile()).redirectOutput(ProcessBuilder.Redirect.DISCARD);
        process.environment().put("TEST_STORE_PASSWORD", root.getFileName().toString() + "-fixture");
        if (process.redirectError(ProcessBuilder.Redirect.INHERIT).start().waitFor() != 0)
            throw new AssertionError(tool);
    }

    private static void signing(Path root) throws Exception {
        Path jar = root.resolve("fixture.jar");
        compose(root, V1_8, false);
        for (String alias : List.of("first", "second")) {
            tool(root, "keytool", "-genkeypair", "-alias", alias, "-dname", "CN=" + alias, "-keyalg", "EC");
            tool(root, "jarsigner", "fixture.jar", alias);
            if (alias.equals("first")) {
                deliver(jar, V1_8, false);
                var partial = Files.copy(jar, root.resolve("partial.jar"));
                try (var zip = FileSystems.newFileSystem(partial)) {
                    var extra = new ClassWriter(0);
                    extra.visit(V1_8, ACC_PUBLIC, "Other", null, "java/lang/Object", null);
                    Files.write(zip.getPath("Other.class"), extra.toByteArray());
                }
                refused(partial, "UNSIGNED_CLASS");
            } else refused(jar, "MIXED_SIGNERS");
        }
    }

    private static void refused(Path jar, String reason) throws Exception {
        try {
            deliver(jar, V1_8, false);
            throw new AssertionError("accepted " + jar);
        } catch (IOException rejected) {
            assert reason.equals(rejected.getMessage()) : rejected;
        }
    }

    static void verify(Path root) throws Exception {
        for (int version : List.of(V1_5, V1_6, V1_8)) {
            byte[] jar = compose(root, version, false);
            assert Arrays.equals(jar, compose(root, version, false));
        }
        compose(root, V1_8, true);
        signing(root);
        for (var markers : List.of(new String[]{"A.SF"}, new String[]{"A.SF", "A.RSA"},
                new String[]{"A.SF", "B.SF", "A.RSA"}, new String[]{"A.SF", "B.DSA"})) {
            try {
                compose(root, V1_8, false, markers);
                throw new AssertionError("malformed signature accepted");
            } catch (IOException | SecurityException rejected) {
                assert rejected.getMessage() != null;
            }
        }
        archive(root.resolve("pack.zip"));
    }

    private static List<String> names(ZipFile zip) {
        return Collections.list(zip.entries()).stream().map(ZipEntry::getName).toList();
    }

    private static void archive(Path path) throws IOException {
        try (var zip = new JarOutputStream(Files.newOutputStream(path))) {
            for (String key : List.of("assets/", "assets/model", "ä")) write(zip, key, new byte[]{1, 2});
        }
        try (var pack = new PackArchive(path.toFile()); var zip = new ZipFile(path.toFile())) {
            for (int i = 0; i < 128; i++) assert pack.getEntry("absent" + i) == null;
            for (String key : List.of("assets/", "assets", "assets/model", "ä"))
                assert pack.getEntry(key).getName().equals(zip.getEntry(key).getName());
            for (int i = 0; i < 4; i++) assert names(pack).equals(names(zip));
            assert pack.entries().nextElement() == pack.entries().nextElement();
            pack.close();
            for (Runnable read : List.<Runnable>of(() -> pack.getEntry("absent"), pack::entries)) {
                try {
                    read.run();
                    throw new AssertionError("index survived pack close");
                } catch (IllegalStateException expected) {}
            }
        }
    }
}
