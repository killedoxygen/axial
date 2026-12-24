package axial;

import java.io.*;
import java.util.*;
import java.util.jar.*;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * One archive of a mod loader with a way to take linked classes. The rest of the loader stays as its authors built
 * it. An archive with any other shape is refused.
 */
final class Loaders {
    private static final String LOAD = "axial/load/", TABLE = LOAD + "Table", BYTES = "(Ljava/lang/String;)[B", LOADER = "Ljava/lang/ClassLoader;";
    private static final String JAR = "cpw/mods/jarhandling/impl/Jar";
    private static final int LIMIT = 64 << 20;

    private interface Edit { boolean apply(ClassNode type); }

    /** Every edit names one class and all of them must apply. A loader has the first shape whose classes it has. */
    private static final List<Map<String, Edit>> SHAPES = List.of(
        knot("net/fabricmc/loader/impl/"),
        knot("net/fabricmc/loader/"),
        knot("org/quiltmc/loader/impl/"),
        // This one still ships the class that it replaces.
        Map.of("net/minecraftforge/securemodules/SecureModuleClassLoader.class", Loaders::layers, JAR + ".class", Loaders::packages),
        Map.of("cpw/mods/cl/ModuleClassLoader.class", Loaders::layers, JAR + "ContentsImpl.class", Loaders::packages),
        Map.of("cpw/mods/cl/ModuleClassLoader.class", Loaders::layers, JAR + ".class", Loaders::packages),
        Map.of("net/neoforged/fml/classloading/ModuleClassLoader.class", Loaders::layers),
        Map.of("cpw/mods/modlauncher/ClassTransformer.class", Loaders::jars),
        Map.of(
            "net/minecraft/launchwrapper/LaunchClassLoader.class", Loaders::wrapper,
            "net/minecraft/launchwrapper/Launch.class", Loaders::launch));

    private static Map<String, Edit> knot(String root) {
        return Map.of(root + "launch/knot/KnotClassDelegate.class", Loaders::delegate,
            root + "launch/knot/Knot.class", type -> loaded(type) && enter(type, root + "game/GameProvider", "launch",
                new InsnNode(DUP), new MethodInsnNode(INVOKESTATIC, LOAD + "Knot", "enter", "(" + LOADER + ")V", false)));
    }

    /** The first versions keep the loader in the object that starts the game. */
    private static boolean launch(ClassNode type) {
        String name = "classLoader", loader = "Lnet/minecraft/launchwrapper/LaunchClassLoader;";
        var field = type.fields.stream().filter(own -> own.name.equals(name) && own.desc.equals(loader)).findFirst();
        if (field.isEmpty()) return false;
        boolean shared = (field.get().access & ACC_STATIC) != 0;
        return enter(type, "java/lang/reflect/Method", "invoke", shared ? new InsnNode(NOP) : new VarInsnNode(ALOAD, 0),
            new FieldInsnNode(shared ? GETSTATIC : GETFIELD, type.name, name, loader), new MethodInsnNode(INVOKESTATIC, LOAD + "Wrapper", "enter", "(" + loader + ")V", false));
    }

    /** Mixin asks this method which classes it came too late for. */
    private static boolean loaded(ClassNode type) {
        var asks = type.methods.stream().filter(method -> method.name.equals("isClassLoaded") && method.desc.equals("(Ljava/lang/String;)Z")).toList();
        if (asks.size() != 1) return false;
        for (var node : asks.get(0).instructions.toArray()) if (node.getOpcode() == IRETURN) {
            asks.get(0).instructions.insertBefore(node, new VarInsnNode(ALOAD, 1));
            asks.get(0).instructions.insertBefore(node, table("missed", "(ZLjava/lang/String;)Z"));
        }
        return true;
    }

    static byte[] patch(byte[] archive) throws IOException {
        var entries = new LinkedHashMap<String, byte[]>();
        long size = 0;
        try (var zip = new ZipInputStream(new ByteArrayInputStream(archive))) {
            for (ZipEntry entry; (entry = zip.getNextEntry()) != null;) {
                byte[] data = zip.readNBytes(LIMIT);
                if ((size += data.length) >= 4L * LIMIT || entries.putIfAbsent(entry.getName(), data) != null) throw new IOException("INVALID_ARCHIVE");
            }
        }
        var edits = SHAPES.stream().filter(shape -> entries.keySet().containsAll(shape.keySet())).findFirst().orElseThrow(() -> new IOException("UNSUPPORTED_LOADER"));
        if (entries.keySet().stream().anyMatch(name -> name.startsWith(LOAD))) throw new IOException("UNSUPPORTED_LOADER");
        int oldest = Integer.MAX_VALUE;
        for (var edit : edits.entrySet()) {
            byte[] source = entries.get(edit.getKey());
            String name = edit.getKey();
            if (source == null || entries.keySet().stream().anyMatch(entry -> entry.startsWith("META-INF/versions/") && entry.endsWith("/" + name)))
                throw new IOException("UNSUPPORTED_LOADER");
            var type = new ClassNode();
            new ClassReader(source).accept(type, 0);
            oldest = Math.min(oldest, type.version);
            if (!edit.getValue().apply(type)) throw new IOException("UNSUPPORTED_LOADER");
            var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
            type.accept(writer);
            entries.put(name, writer.toByteArray());
        }
        entries.keySet().removeIf(name -> name.matches(Delivery.SIGNATURE));
        entries.computeIfPresent(JarFile.MANIFEST_NAME, (name, data) -> unsigned(data));
        // Forge looks for mods in this archive as well, and versions of that time read no class newer than Java 7.
        var helpers = new ArrayDeque<String>();
        for (String edited : new TreeSet<>(edits.keySet())) helpers.addAll(helpers(entries.get(edited)));
        while (!helpers.isEmpty()) {
            String helper = helpers.pop() + ".class";
            if (entries.containsKey(helper)) continue;
            try (var source = Loaders.class.getResourceAsStream("/" + helper)) {
                if (source == null) throw new IOException("MISSING_HELPER");
                byte[] type = source.readAllBytes();
                if (oldest < V1_7) type[7] = V1_7;
                entries.put(helper, type);
                helpers.addAll(helpers(type));
            }
        }
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var entry : entries.entrySet()) if (!entry.getKey().endsWith("/")) Delivery.write(zip, entry.getKey(), entry.getValue(), false);
        }
        return bytes.toByteArray();
    }

    private static Set<String> helpers(byte[] type) {
        var names = new TreeSet<String>();
        new ClassReader(type).accept(new ClassRemapper(new ClassNode(), new Remapper(ASM9) {
            @Override public String map(String name) {
                if (name.startsWith(LOAD)) names.add(name);
                return name;
            }
        }), 0);
        return names;
    }

    /** The manifest without the digests of its old signature. */
    private static byte[] unsigned(byte[] data) {
        try {
            var manifest = new Manifest(new ByteArrayInputStream(data));
            for (var attributes : manifest.getEntries().values()) attributes.keySet().removeIf(key -> key.toString().toUpperCase(Locale.ROOT).contains("-DIGEST"));
            var out = new ByteArrayOutputStream();
            manifest.write(out);
            return out.toByteArray();
        } catch (IOException invalid) {
            throw new UncheckedIOException(invalid);
        }
    }

    private static MethodInsnNode table(String name, String descriptor) { return new MethodInsnNode(INVOKESTATIC, TABLE, name, descriptor, false); }

    /** Return the linked class first. Report what the original method returns otherwise. */
    private static void serve(ClassNode type, MethodNode original, String owner, int name, AbstractInsnNode... ready) {
        var method = new MethodNode(original.access, original.name, original.desc, null, original.exceptions.toArray(String[]::new));
        original.name = "axial$" + original.name;
        original.access = original.access & ~(ACC_PUBLIC | ACC_PROTECTED) | ACC_PRIVATE | ACC_SYNTHETIC;
        var parameters = Type.getArgumentTypes(method.desc);
        int found = 1;
        for (var parameter : parameters) found += parameter.getSize();
        var own = new Label();
        for (var node : ready) method.instructions.add(node);
        if (ready.length > 0) method.visitJumpInsn(IFEQ, own);
        method.visitVarInsn(ALOAD, name);
        method.visitMethodInsn(INVOKESTATIC, owner, "get", BYTES, false);
        method.visitVarInsn(ASTORE, found);
        method.visitVarInsn(ALOAD, found);
        method.visitJumpInsn(IFNULL, own);
        method.visitVarInsn(ALOAD, found);
        method.visitInsn(ARETURN);
        method.visitLabel(own);
        method.visitFrame(F_SAME, 0, null, 0, null);
        method.visitVarInsn(ALOAD, 0);
        int slot = 1;
        for (var parameter : parameters) {
            method.visitVarInsn(parameter.getOpcode(ILOAD), slot);
            slot += parameter.getSize();
        }
        method.visitMethodInsn(INVOKESPECIAL, type.name, original.name, original.desc, false);
        method.visitVarInsn(ALOAD, name);
        method.visitMethodInsn(INVOKESTATIC, owner, "put", "([BLjava/lang/String;)[B", false);
        method.visitInsn(ARETURN);
        type.methods.add(method);
    }

    /**
     * The loader searches all archives for each class to find out where it came from. Once per archive is enough.
     * Generated classes carry the metadata of the class that uses them.
     */
    private static void origin(ClassNode type, MethodNode original) {
        var method = new MethodNode(original.access, original.name, original.desc, null, original.exceptions.toArray(String[]::new));
        original.name = "axial$" + original.name;
        String result = Type.getReturnType(method.desc).getInternalName();
        int last = Type.getArgumentTypes(method.desc).length, found = last + 1;
        var own = new Label();
        method.visitVarInsn(ALOAD, 1);
        method.visitMethodInsn(INVOKESTATIC, TABLE, "origin", "(Ljava/lang/String;)Ljava/lang/Object;", false);
        method.visitTypeInsn(CHECKCAST, result);
        method.visitVarInsn(ASTORE, found);
        method.visitVarInsn(ALOAD, found);
        method.visitJumpInsn(IFNULL, own);
        method.visitVarInsn(ALOAD, found);
        method.visitInsn(ARETURN);
        method.visitLabel(own);
        method.visitFrame(F_APPEND, 1, new Object[]{result}, 0, null);
        method.visitVarInsn(ALOAD, 0);
        method.visitVarInsn(ALOAD, 1);
        method.visitMethodInsn(INVOKESTATIC, TABLE, "source", "(Ljava/lang/String;)Ljava/lang/String;", false);
        if (last == 2) method.visitVarInsn(ALOAD, 2);
        method.visitMethodInsn(INVOKESPECIAL, type.name, original.name, original.desc, false);
        method.visitVarInsn(ASTORE, found);
        method.visitVarInsn(ALOAD, found);
        method.visitVarInsn(ALOAD, 1);
        method.visitMethodInsn(INVOKESTATIC, TABLE, "origin", "(Ljava/lang/Object;Ljava/lang/String;)V", false);
        method.visitVarInsn(ALOAD, found);
        method.visitInsn(ARETURN);
        type.methods.add(method);
    }

    private static boolean delegate(ClassNode type) {
        int edited = 0;
        if (type.fields.stream().noneMatch(field -> field.name.equals("transformInitialized") && field.desc.equals("Z"))) return false;
        for (var method : List.copyOf(type.methods)) {
            var parameters = Type.getArgumentTypes(method.desc);
            if (method.name.equals("getPostMixinClassByteArray") && calls(method, null, "transformClassBytes").size() == 1) {
                int name = parameters[0].getClassName().equals("java.lang.String") ? 1 : 2;
                var reads = calls(method, type.name, "getPreMixinClassByteArray");
                var allows = calls(method, type.name, "canTransformClass");
                if (!parameters[name - 1].getClassName().equals("java.lang.String") || reads.size() != 1 || allows.size() != 1
                    || !(reads.get(0).getNext() instanceof VarInsnNode read) || read.getOpcode() != ASTORE
                    || method.instructions.indexOf(read) > method.instructions.indexOf(allows.get(0))) return false;
                method.instructions.insert(allows.get(0), table("changes", "(Z[B)Z"));
                method.instructions.insert(allows.get(0), new VarInsnNode(ALOAD, read.var));
                serve(type, method, TABLE, name, new VarInsnNode(ALOAD, 0), new FieldInsnNode(GETFIELD, type.name, "transformInitialized", "Z"));
                edited++;
            }
            if (method.name.equals("getMetadata") && parameters[0].getClassName().equals("java.lang.String")) {
                origin(type, method);
                edited++;
            }
        }
        return edited == 2;
    }

    private static boolean layers(ClassNode type) {
        var define = type.methods.stream().filter(method -> method.name.equals("readerToClass")).toList();
        if (define.size() != 1) return false;
        var reads = calls(define.get(0), type.name, "getClassBytes");
        var transforms = calls(define.get(0), type.name, "maybeTransformClassBytes");
        if (reads.size() != 1 || transforms.size() != 1 || !transforms.get(0).desc.equals("([BLjava/lang/String;Ljava/lang/String;)[B")) return false;
        var source = reads.get(0);
        var parameters = Type.getArgumentTypes(source.desc);
        String text = "Ljava/lang/String;";
        if (!source.desc.endsWith(text + ")[B")) return false;
        if (source.getOpcode() == INVOKESTATIC) {
            // This becomes a method of the loader itself, so the loader goes below the arguments.
            AbstractInsnNode first = source;
            for (var parameter : parameters) if (!((first = first.getPrevious()) instanceof VarInsnNode load) || load.getOpcode() != parameter.getOpcode(ILOAD)) return false;
            define.get(0).instructions.insertBefore(first, new VarInsnNode(ALOAD, 0));
        }
        // A linked class needs no source. The transform then keeps it.
        var read = new MethodNode(ACC_PRIVATE | ACC_SYNTHETIC, "axial$read", source.desc, null, null);
        int name = parameters.length, bytes = name + 1;
        read.visitVarInsn(ALOAD, 0);
        read.visitVarInsn(ALOAD, name);
        read.visitMethodInsn(INVOKESTATIC, LOAD + "Layers", "get", "(" + LOADER + text + ")[B", false);
        read.visitInsn(DUP);
        read.visitVarInsn(ASTORE, bytes);
        var own = new Label();
        read.visitJumpInsn(IFNULL, own);
        read.visitVarInsn(ALOAD, bytes);
        read.visitInsn(ARETURN);
        read.visitLabel(own);
        read.visitFrame(F_APPEND, 1, new Object[]{"[B"}, 0, null);
        for (int i = source.getOpcode() == INVOKESTATIC ? 1 : 0; i <= name; i++) read.visitVarInsn(ALOAD, i);
        read.visitMethodInsn(source.getOpcode(), type.name, source.name, source.desc, false);
        read.visitVarInsn(ASTORE, bytes);
        for (int i : new int[]{0, 0, bytes, name}) read.visitVarInsn(ALOAD, i);
        read.visitInsn(ACONST_NULL);
        read.visitMethodInsn(INVOKEVIRTUAL, type.name, "maybeTransformClassBytes", transforms.get(0).desc, false);
        read.visitVarInsn(ALOAD, name);
        read.visitMethodInsn(INVOKESTATIC, LOAD + "Layers", "put", "(" + LOADER + "[B" + text + ")[B", false);
        read.visitInsn(ARETURN);
        type.methods.add(read);
        var keep = new MethodNode(ACC_PRIVATE | ACC_SYNTHETIC, "axial$keep", transforms.get(0).desc, null, null);
        keep.visitVarInsn(ALOAD, 1);
        keep.visitInsn(ARETURN);
        type.methods.add(keep);
        source.name = read.name;
        source.setOpcode(INVOKESPECIAL);
        transforms.get(0).name = keep.name;
        transforms.get(0).setOpcode(INVOKESPECIAL);
        return true;
    }

    /** The method that walks through all files of an archive to find its packages. */
    private static boolean packages(ClassNode type) {
        String set = "Ljava/util/Set;", texts = "[Ljava/lang/String;", helper = LOAD + "Layers";
        var walks = type.methods.stream().filter(method -> method.desc.endsWith(")" + set)
            && !(calls(method, "java/nio/file/Files", "walk").isEmpty() && calls(method, "java/nio/file/Files", "walkFileTree").isEmpty())).toList();
        if (walks.size() != 1) return false;
        var original = walks.get(0);
        boolean without = original.desc.equals("(" + texts + ")" + set);
        if (!without && !original.desc.equals("()" + set)) return false;
        var method = new MethodNode(original.access, original.name, original.desc, null, original.exceptions.toArray(String[]::new));
        original.name = "axial$" + original.name;
        original.access = ACC_PRIVATE | ACC_SYNTHETIC;
        int found = without ? 2 : 1;
        Runnable names = () -> {
            if (without) method.visitVarInsn(ALOAD, 1);
            else {
                method.visitInsn(ICONST_0);
                method.visitTypeInsn(ANEWARRAY, "java/lang/String");
            }
        };
        var own = new Label();
        method.visitVarInsn(ALOAD, 0);
        names.run();
        method.visitMethodInsn(INVOKESTATIC, helper, "packages", "(Ljava/lang/Object;" + texts + ")" + set, false);
        method.visitVarInsn(ASTORE, found);
        method.visitVarInsn(ALOAD, found);
        method.visitJumpInsn(IFNULL, own);
        method.visitVarInsn(ALOAD, found);
        method.visitInsn(ARETURN);
        method.visitLabel(own);
        method.visitFrame(F_APPEND, 1, new Object[]{"java/util/Set"}, 0, null);
        method.visitVarInsn(ALOAD, 0);
        if (without) method.visitVarInsn(ALOAD, 1);
        method.visitMethodInsn(INVOKESPECIAL, type.name, original.name, original.desc, false);
        method.visitVarInsn(ASTORE, found);
        method.visitVarInsn(ALOAD, found);
        method.visitVarInsn(ALOAD, 0);
        names.run();
        method.visitMethodInsn(INVOKESTATIC, helper, "packages", "(" + set + "Ljava/lang/Object;" + texts + ")V", false);
        method.visitVarInsn(ALOAD, found);
        method.visitInsn(ARETURN);
        type.methods.add(method);
        return true;
    }

    /** One loader for all archives. It can also ask for classes that it will not define. */
    private static boolean jars(ClassNode type) {
        var transform = type.methods.stream().filter(method -> method.name.equals("transform")).toList();
        if (transform.size() != 1 || type.fields.stream().noneMatch(field -> field.desc.equals("Lcpw/mods/modlauncher/TransformingClassLoader;"))) return false;
        String text = "Ljava/lang/String;", desc = transform.get(0).desc;
        if (desc.equals("([B" + text + ")[B")) serve(type, transform.get(0), LOAD + "Jars", 2);
        else if (desc.equals("([B" + text + text + ")[B")) serve(type, transform.get(0), LOAD + "Jars", 2, new LdcInsnNode("classloading"), new VarInsnNode(ALOAD, 3),
            new MethodInsnNode(INVOKEVIRTUAL, "java/lang/Object", "equals", "(Ljava/lang/Object;)Z", false));
        else return false;
        return true;
    }

    private static boolean wrapper(ClassNode type) {
        var run = type.methods.stream().filter(method -> method.name.equals("runTransformers") && method.desc.equals("(Ljava/lang/String;Ljava/lang/String;[B)[B")).toList();
        if (run.size() != 1) return false;
        serve(type, run.get(0), LOAD + "Wrapper", 2);
        return true;
    }

    private static List<MethodInsnNode> calls(MethodNode method, String owner, String name) {
        var found = new ArrayList<MethodInsnNode>();
        for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.name.equals(name) && (owner == null || call.owner.equals(owner))) found.add(call);
        return found;
    }

    /** Put a call in front of the only one that enters the game. */
    private static boolean enter(ClassNode type, String owner, String name, AbstractInsnNode... code) {
        MethodNode found = null;
        AbstractInsnNode at = null;
        for (var method : type.methods) for (var call : calls(method, owner, name)) {
            if (at != null) return false;
            found = method;
            at = call;
        }
        if (at == null) return false;
        for (var node : code) found.instructions.insertBefore(at, node);
        return true;
    }
}
