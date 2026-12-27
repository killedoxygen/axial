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
    private static final String JARS = "cpw/mods/jarhandling/impl/", JAR = JARS + "Jar", SIGNATURES = LOAD + "Signatures", UNION = "cpw/mods/niofs/union/UnionFileSystem.class";
    private static final String STARTER = "cpw/mods/bootstraplauncher/", NAMED = STARTER + "Named", SECURE_JAR = "cpw/mods/jarhandling/SecureJar", PATH = "Ljava/nio/file/Path;";
    private static final int LIMIT = 64 << 20;

    private interface Edit { boolean apply(ClassNode type); }

    /** Every edit names one class and all of them must apply. A loader has the first shape whose classes it has. */
    private static final List<Map<String, Edit>> SHAPES = List.of(
        knot("net/fabricmc/loader/impl/"),
        knot("net/fabricmc/loader/"),
        knot("org/quiltmc/loader/impl/"),
        // This one still ships the class that it replaces.
        Map.of("net/minecraftforge/securemodules/SecureModuleClassLoader.class", Loaders::layers, JAR + ".class", Loaders::archive, UNION, Loaders::files),
        // This one describes a module in a single pass over its archive.
        Map.of("cpw/mods/cl/ModuleClassLoader.class", Loaders::layers, JAR + "ContentsImpl.class", Loaders::manifest, JAR + "SigningData.class", Loaders::signatures, UNION, Loaders::files,
            "cpw/mods/jarhandling/impl/ModuleDescriptorFactory.class", type -> true),
        Map.of("cpw/mods/cl/ModuleClassLoader.class", Loaders::layers, JAR + "ContentsImpl.class", Loaders::contents, JAR + "SigningData.class", Loaders::signatures, UNION, Loaders::files),
        Map.of("cpw/mods/cl/ModuleClassLoader.class", Loaders::layers, JAR + ".class", Loaders::archive, UNION, Loaders::files),
        Map.of("net/neoforged/fml/classloading/ModuleClassLoader.class", Loaders::layers),
        Map.of("cpw/mods/modlauncher/ClassTransformer.class", Loaders::jars, "cpw/mods/modlauncher/Launcher.class", Loaders::launcher),
        Map.of(
            "net/minecraft/launchwrapper/LaunchClassLoader.class", Loaders::wrapper,
            "net/minecraft/launchwrapper/Launch.class", Loaders::launch));

    /** Edits for the versions of a loader that have these classes in a known shape. */
    private static final Map<String, Edit> OPTIONAL = new HashMap<>(Map.of(
        "cpw/mods/modlauncher/TransformingClassLoader$DelegatedClassLoader.class", Loaders::classes,
        "net/fabricmc/loader/impl/launch/MappingConfiguration.class", Loaders::names,
        "net/fabricmc/loader/impl/FabricLoaderImpl.class", Loaders::tweakers,
        "net/fabricmc/loader/impl/game/patch/GameTransformer.class", Loaders::patches,
        "net/fabricmc/loader/impl/launch/knot/MixinServiceKnot.class", Loaders::resources,
        "org/quiltmc/loader/impl/launch/knot/MixinServiceKnot.class", Loaders::resources,
        "net/fabricmc/loader/impl/game/minecraft/MinecraftGameProvider.class", Loaders::log,
        "org/quiltmc/loader/impl/game/minecraft/MinecraftGameProvider.class", Loaders::log));

    static {
        OPTIONAL.put("net/neoforged/fml/loading/FMLLoader.class", type -> Library.modules(type, LOAD + "Modules"));
        for (String root : List.of("net/fabricmc/loader/impl/", "net/fabricmc/loader/", "org/quiltmc/loader/impl/"))
            for (String type : List.of("KnotClassLoader", "KnotCompatibilityClassLoader")) OPTIONAL.put(root + "launch/knot/" + type + ".class", Loaders::unlocked);
    }

    private static Map<String, Edit> knot(String root) {
        return Map.of(root + "launch/knot/KnotClassDelegate.class", Loaders::delegate,
            root + "launch/knot/Knot.class", type -> loaded(type) && enter(type, root + "game/GameProvider", "launch",
                new InsnNode(DUP), knot("enter", "(" + LOADER + ")V")));
    }

    /** The loader starts the log of the game, which another thread can do. */
    private static boolean log(ClassNode type) {
        int edited = 0;
        for (var method : type.methods) for (var call : calls(method, type.name, "setupLogHandler")) {
            if (call.getOpcode() != INVOKESPECIAL || !call.desc.matches("\\(L[^;]+;Z\\)V")) return false;
            method.instructions.set(call, knot("log", "(Ljava/lang/Object;Ljava/lang/Object;Z)V"));
            edited++;
        }
        return edited > 0;
    }

    private static MethodInsnNode knot(String name, String descriptor) { return new MethodInsnNode(INVOKESTATIC, LOAD + "Knot", name, descriptor, false); }

    /** Starts a method with an answer, unless the test jumps to its own code. What the test leaves behind goes. */
    private static void unless(InsnList code, int jump, String left, List<AbstractInsnNode> test, AbstractInsnNode... answer) {
        var own = new LabelNode();
        var start = new InsnList();
        test.forEach(start::add);
        start.add(new JumpInsnNode(jump, own));
        for (var node : answer) start.add(node);
        start.add(own);
        start.add(left == null ? new FrameNode(F_SAME, 0, null, 0, null) : new FrameNode(F_SAME1, 0, null, 1, new Object[]{left}));
        if (left != null) start.add(new InsnNode(POP));
        code.insert(start);
    }

    /** Whether there are names for the game takes reading all of them. */
    private static boolean names(ClassNode type) {
        for (var method : type.methods) if (method.name.equals("hasAnyMappings") && method.desc.equals("()Z")) {
            var code = method.instructions;
            for (var node : code.toArray()) if (node.getOpcode() == IRETURN) code.insertBefore(node, knot("named", "(Z)Z"));
            unless(code, IFEQ, null, List.of(knot("named", "()Z")), new InsnNode(ICONST_1), new InsnNode(IRETURN));
            return true;
        }
        return false;
    }

    /** Mixin reads the settings of every mod, and from a signed archive only after checking who signed it. */
    private static boolean resources(ClassNode type) {
        String stream = "Ljava/io/InputStream;";
        for (var method : type.methods) if (method.name.equals("getResourceAsStream") && method.desc.equals("(Ljava/lang/String;)" + stream)) {
            var code = method.instructions;
            for (var node : code.toArray()) if (node.getOpcode() == ARETURN) {
                code.insertBefore(node, new VarInsnNode(ALOAD, 1));
                code.insertBefore(node, knot("resource", "(" + stream + "Ljava/lang/String;)" + stream));
            }
            unless(code, IFNULL, "java/io/InputStream", List.of(new VarInsnNode(ALOAD, 1), knot("resource", "(Ljava/lang/String;)" + stream), new InsnNode(DUP)), new InsnNode(ARETURN));
            return true;
        }
        return false;
    }

    /** The loader opens every mod that gives access to more of the game, to read one small file. */
    private static boolean tweakers(ClassNode type) {
        for (var method : type.methods) if (method.name.equals("loadClassTweakers")) {
            var paths = calls(method, "net/fabricmc/loader/api/ModContainer", "findPath");
            var readers = calls(method, "java/nio/file/Files", "newBufferedReader");
            if (paths.size() != 1 || readers.size() != 1 || !readers.get(0).desc.equals("(Ljava/nio/file/Path;)Ljava/io/BufferedReader;")) return false;
            method.instructions.set(paths.get(0), knot("tweaker", "(Ljava/lang/Object;Ljava/lang/String;)Ljava/util/Optional;"));
            method.instructions.set(readers.get(0), knot("tweaker", readers.get(0).desc));
            return true;
        }
        return false;
    }

    /** The loader changes the entry point of the game, which the table has with that change. */
    private static boolean patches(ClassNode type) {
        MethodNode locate = null, transform = null;
        for (var method : type.methods) {
            if (method.name.equals("locateEntrypoints") && method.desc.matches("\\(L[^;]+;L[^;]+;\\)V")) locate = method;
            if (method.name.equals("transform") && method.desc.equals(BYTES)) transform = method;
        }
        if (locate == null || transform == null || type.fields.stream().noneMatch(field -> field.name.equals("patchedClasses") && field.desc.equals("Ljava/util/Map;"))) return false;
        for (var node : locate.instructions.toArray()) if (node.getOpcode() == RETURN) {
            locate.instructions.insertBefore(node, new VarInsnNode(ALOAD, 0));
            locate.instructions.insertBefore(node, new FieldInsnNode(GETFIELD, type.name, "patchedClasses", "Ljava/util/Map;"));
            locate.instructions.insertBefore(node, knot("patched", "(Ljava/util/Map;)V"));
        }
        unless(locate.instructions, IFEQ, null, List.of(new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, 1), new VarInsnNode(ALOAD, 2),
            knot("later", "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Object;)Z")), new InsnNode(RETURN));
        unless(transform.instructions, IFEQ, null, List.of(new VarInsnNode(ALOAD, 1), knot("unpatched", "(Ljava/lang/String;)Z")), new InsnNode(ACONST_NULL), new InsnNode(ARETURN));
        return true;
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

    /**
     * Mixin asks this for all of its targets, which here can happen while another thread already waits for Mixin with one
     * of them. The answer needs no lock, and such a class is not loaded yet.
     */
    private static boolean unlocked(ClassNode type) {
        boolean edited = false;
        for (var method : type.methods) if (method.name.equals("isClassLoaded") && method.desc.equals("(Ljava/lang/String;)Z"))
            for (var node : method.instructions.toArray()) if (node.getOpcode() == MONITORENTER || node.getOpcode() == MONITOREXIT) {
                method.instructions.set(node, new InsnNode(POP));
                edited = true;
            }
        return edited;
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
        if (entries.containsKey(STARTER + "BootstrapLauncher.class")) return starter(entries);
        var shape = SHAPES.stream().filter(edits -> entries.keySet().containsAll(edits.keySet())).findFirst().orElseThrow(() -> new IOException("UNSUPPORTED_LOADER"));
        var edits = new HashMap<>(shape);
        OPTIONAL.forEach((name, edit) -> { if (entries.containsKey(name)) edits.put(name, edit); });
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
            if (!edit.getValue().apply(type)) {
                if (shape.containsKey(name)) throw new IOException("UNSUPPORTED_LOADER");
                continue;
            }
            var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
            type.accept(writer);
            entries.put(name, writer.toByteArray());
        }
        entries.keySet().removeIf(name -> name.matches(Delivery.SIGNATURE));
        entries.computeIfPresent(JarFile.MANIFEST_NAME, (name, data) -> unsigned(data));
        // Forge looks for mods in this archive as well, and versions of that time read no class newer than Java 7.
        var helpers = new ArrayDeque<>(List.of(LOAD + "Image"));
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
        return archive(entries);
    }

    private static byte[] archive(Map<String, byte[]> entries) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var entry : entries.entrySet()) if (!entry.getKey().endsWith("/")) Delivery.write(zip, entry.getKey(), entry.getValue(), false);
        }
        return bytes.toByteArray();
    }

    /**
     * The archive that starts a loader of modules. It opens every archive of the class path to learn which module that
     * is. A version with another shape stays as it is.
     */
    private static byte[] starter(Map<String, byte[]> entries) throws IOException {
        var type = new ClassNode();
        new ClassReader(entries.get(STARTER + "BootstrapLauncher.class")).accept(type, 0);
        for (var method : type.methods) if (method.name.equals("main") || method.name.equals("run")) {
            if (!asks(method) && !makes(method)) continue;
            var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
            type.accept(writer);
            entries.put(type.name + ".class", writer.toByteArray());
            entries.put(NAMED + ".class", named());
            for (String helper : List.of("Names", "Found")) try (var source = Loaders.class.getResourceAsStream("/" + LOAD + helper + ".class")) {
                entries.put(STARTER + "Axial" + helper + ".class", Library.renamed(source.readAllBytes(), STARTER + "Axial"));
            }
            return archive(entries);
        }
        return archive(entries);
    }

    private static MethodInsnNode module() { return new MethodInsnNode(INVOKESTATIC, STARTER + "AxialNames", "of", "(" + PATH + ")Ljava/lang/String;", false); }

    /** Newer versions open an archive, ask for its name and close it again. A known name goes to where that ends. */
    private static boolean asks(MethodNode method) {
        for (var open : calls(method, "cpw/mods/jarhandling/JarContents", "of")) {
            if (!open.desc.startsWith("(" + PATH + ")") || !(open.getPrevious() instanceof VarInsnNode path)) continue;
            VarInsnNode name = null;
            for (var node = open.getNext(); node != null; node = node.getNext()) {
                if (name == null && node instanceof MethodInsnNode ask && ask.name.equals("name") && node.getNext() instanceof VarInsnNode kept) name = kept;
                if (name == null || !(node instanceof JumpInsnNode end) || end.getOpcode() != IFNULL) continue;
                var known = new InsnList();
                for (var step : List.of(new VarInsnNode(ALOAD, path.var), module(), new InsnNode(DUP), new VarInsnNode(ASTORE, name.var), new JumpInsnNode(IFNONNULL, end.label))) known.add(step);
                method.instructions.insertBefore(path, known);
                return true;
            }
        }
        return false;
    }

    /** Older ones make a module of the archive and then use nothing but its name. */
    private static boolean makes(MethodNode method) {
        for (var make : calls(method, SECURE_JAR, "from")) if (make.desc.equals("([" + PATH + ")L" + SECURE_JAR + ";")) {
            make.owner = NAMED;
            make.itf = false;
            return true;
        }
        return false;
    }

    /** A module of which only the name matters, or the whole one while that is unknown. */
    private static byte[] named() {
        var type = new ClassNode();
        type.visit(V16, ACC_FINAL | ACC_SUPER, NAMED, null, "java/lang/Object", new String[]{SECURE_JAR});
        type.visitField(ACC_PRIVATE | ACC_FINAL, "name", "Ljava/lang/String;", null, null);
        var create = type.visitMethod(ACC_PRIVATE, "<init>", "(Ljava/lang/String;)V", null, null);
        create.visitVarInsn(ALOAD, 0);
        create.visitMethodInsn(INVOKESPECIAL, "java/lang/Object", "<init>", "()V", false);
        create.visitVarInsn(ALOAD, 0);
        create.visitVarInsn(ALOAD, 1);
        create.visitFieldInsn(PUTFIELD, NAMED, "name", "Ljava/lang/String;");
        create.visitInsn(RETURN);
        var name = type.visitMethod(ACC_PUBLIC, "name", "()Ljava/lang/String;", null, null);
        name.visitVarInsn(ALOAD, 0);
        name.visitFieldInsn(GETFIELD, NAMED, "name", "Ljava/lang/String;");
        name.visitInsn(ARETURN);
        var from = type.visitMethod(ACC_STATIC, "from", "([" + PATH + ")L" + SECURE_JAR + ";", null, null);
        var own = new Label();
        from.visitVarInsn(ALOAD, 0);
        from.visitInsn(ICONST_0);
        from.visitInsn(AALOAD);
        from.visitMethodInsn(INVOKESTATIC, STARTER + "AxialNames", "of", module().desc, false);
        from.visitVarInsn(ASTORE, 1);
        from.visitVarInsn(ALOAD, 1);
        from.visitJumpInsn(IFNULL, own);
        from.visitTypeInsn(NEW, NAMED);
        from.visitInsn(DUP);
        from.visitVarInsn(ALOAD, 1);
        from.visitMethodInsn(INVOKESPECIAL, NAMED, "<init>", "(Ljava/lang/String;)V", false);
        from.visitInsn(ARETURN);
        from.visitLabel(own);
        from.visitFrame(F_APPEND, 1, new Object[]{"java/lang/String"}, 0, null);
        from.visitVarInsn(ALOAD, 0);
        from.visitMethodInsn(INVOKESTATIC, SECURE_JAR, "from", "([" + PATH + ")L" + SECURE_JAR + ";", true);
        from.visitInsn(ARETURN);
        var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
        type.accept(writer);
        return writer.toByteArray();
    }

    static Set<String> helpers(byte[] type) {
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

    /** Return the linked class first. Report what the original method returns otherwise. A call that is not ready only asks for the original. */
    private static void serve(ClassNode type, MethodNode original, String owner, int name, AbstractInsnNode... ready) {
        var method = new MethodNode(original.access, original.name, original.desc, null, original.exceptions.toArray(String[]::new));
        original.name = "axial$" + original.name;
        original.access = original.access & ~(ACC_PUBLIC | ACC_PROTECTED) | ACC_PRIVATE | ACC_SYNTHETIC;
        var parameters = Type.getArgumentTypes(method.desc);
        int found = 1;
        for (var parameter : parameters) found += parameter.getSize();
        Label own = new Label(), other = new Label();
        for (var node : ready) method.instructions.add(node);
        if (ready.length > 0) method.visitJumpInsn(IFEQ, other);
        method.visitVarInsn(ALOAD, name);
        method.visitMethodInsn(INVOKESTATIC, owner, "get", BYTES, false);
        method.visitVarInsn(ASTORE, found);
        method.visitVarInsn(ALOAD, found);
        method.visitJumpInsn(IFNULL, own);
        method.visitVarInsn(ALOAD, found);
        method.visitInsn(ARETURN);
        for (var path : ready.length == 0 ? List.of(own) : List.of(own, other)) {
            method.visitLabel(path);
            method.visitFrame(F_SAME, 0, null, 0, null);
            method.visitVarInsn(ALOAD, 0);
            int slot = 1;
            for (var parameter : parameters) {
                method.visitVarInsn(parameter.getOpcode(ILOAD), slot);
                slot += parameter.getSize();
            }
            method.visitMethodInsn(INVOKESPECIAL, type.name, original.name, original.desc, false);
            if (path == own) {
                method.visitVarInsn(ALOAD, name);
                method.visitMethodInsn(INVOKESTATIC, owner, "put", "([BLjava/lang/String;)[B", false);
            }
            method.visitInsn(ARETURN);
        }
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
        unlocked(type);
        if (type.fields.stream().noneMatch(field -> field.name.equals("transformInitialized") && field.desc.equals("Z"))) return false;
        for (var method : List.copyOf(type.methods)) {
            if (method.name.equals("initializeTransformers") && method.desc.equals("()V")) {
                method.instructions.insert(knot("logged", "()V"));
                edited++;
            }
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
        return edited == 3;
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

    /** Another thread can open an archive before the loader asks for it. */
    private static boolean files(ClassNode type) {
        int edited = 0;
        for (var method : type.methods) for (var call : calls(method, "java/nio/file/FileSystems", "newFileSystem")) {
            if (!call.desc.equals("(Ljava/nio/file/Path;)Ljava/nio/file/FileSystem;")) continue;
            method.instructions.set(call, new MethodInsnNode(INVOKESTATIC, LOAD + "Archives", "open", call.desc, false));
            edited++;
        }
        for (var method : type.methods) for (var call : calls(method, "java/nio/file/Files", "newByteChannel"))
            method.instructions.set(call, new MethodInsnNode(INVOKESTATIC, LOAD + "Contents", "newByteChannel", call.desc, false));
        return edited == 1 && unions(type);
    }

    /** The loader opens every archive as it learns of it. Each question about a file goes to all of them. */
    private static boolean unions(ClassNode type) {
        String unions = LOAD + "Unions", path = "Ljava/nio/file/Path;", list = "Ljava/util/List;", map = "Ljava/util/Map;", bases = "basepaths";
        int archives = 0, opened = 0, asked = 0, first = 0;
        for (var method : type.methods) {
            if (method.desc.equals("(" + path + ")Z") && !calls(method, "java/nio/file/Files", "isDirectory").isEmpty()) {
                for (var node : method.instructions.toArray()) if (node.getOpcode() == IRETURN) {
                    method.instructions.insertBefore(node, new VarInsnNode(ALOAD, 0));
                    method.instructions.insertBefore(node, new MethodInsnNode(INVOKESTATIC, unions, "now", "(Z" + path + ")Z", false));
                    archives++;
                }
            }
            boolean asks = method.desc.startsWith("(Lcpw/mods/niofs/union/UnionPath;");
            for (var node : method.instructions.toArray()) if (node instanceof FieldInsnNode field && field.owner.equals(type.name)) {
                if (field.getOpcode() == PUTFIELD && field.desc.equals(map)) {
                    for (var own : List.of(new VarInsnNode(ALOAD, 0), new FieldInsnNode(GETFIELD, type.name, bases, list),
                        new MethodInsnNode(INVOKESTATIC, unions, "open", "(" + map + list + ")" + map, false))) method.instructions.insertBefore(node, own);
                    opened++;
                } else if (asks && field.name.equals(bases) && node.getNext() instanceof MethodInsnNode loop && loop.name.equals("iterator")) {
                    method.instructions.insertBefore(loop, new VarInsnNode(ALOAD, 1));
                    method.instructions.insertBefore(loop, new MethodInsnNode(INVOKESTATIC, unions, "having", "(" + list + path + ")" + list, false));
                    asked++;
                }
            }
            if (asks && method.name.equals("findFirstFiltered") && method.desc.endsWith(")Ljava/util/Optional;")) {
                var own = new LabelNode();
                var start = new InsnList();
                for (var node : List.of(new VarInsnNode(ALOAD, 0), new FieldInsnNode(GETFIELD, type.name, bases, list), new VarInsnNode(ALOAD, 1),
                    new MethodInsnNode(INVOKESTATIC, unions, "having", "(" + list + path + ")" + list, false), new MethodInsnNode(INVOKEINTERFACE, "java/util/List", "isEmpty", "()Z", true),
                    new JumpInsnNode(IFEQ, own), new MethodInsnNode(INVOKESTATIC, "java/util/Optional", "empty", "()Ljava/util/Optional;", false), new InsnNode(ARETURN),
                    own, new FrameNode(F_SAME, 0, null, 0, null))) start.add(node);
                method.instructions.insert(start);
                first++;
            }
        }
        return archives == 1 && opened == 1 && asked > 0 && first == 1;
    }

    private static boolean contents(ClassNode type) {
        if (!packages(type) || !manifest(type)) return false;
        services(type);
        return true;
    }

    /** The table has the services of each archive. A loader that reads them in another way goes on reading them. */
    private static void services(ClassNode type) {
        String list = "Ljava/util/List;", helper = LOAD + "Layers";
        for (var method : type.methods) {
            if (!method.desc.equals("()" + list) || Arrays.stream(method.instructions.toArray()).noneMatch(node -> node instanceof LdcInsnNode text && "META-INF/services/".equals(text.cst))) continue;
            FieldInsnNode kept = null;
            var ends = new ArrayList<AbstractInsnNode>();
            for (var node : method.instructions) {
                if (kept == null && node instanceof FieldInsnNode read && read.getOpcode() == GETFIELD && read.desc.equals(list)) kept = read;
                if (node.getOpcode() == ARETURN) ends.add(node);
            }
            if (kept == null || ends.size() != 1) return;
            var known = new InsnList();
            for (var node : List.of(new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, 0), new FieldInsnNode(GETFIELD, type.name, kept.name, list), new VarInsnNode(ALOAD, 0),
                new MethodInsnNode(INVOKESTATIC, helper, "services", "(" + list + "Ljava/lang/Object;)" + list, false), new FieldInsnNode(PUTFIELD, type.name, kept.name, list))) known.add(node);
            method.instructions.insert(known);
            method.instructions.insertBefore(ends.get(0), new VarInsnNode(ALOAD, 0));
            method.instructions.insertBefore(ends.get(0), new MethodInsnNode(INVOKESTATIC, helper, "found", "(" + list + "Ljava/lang/Object;)" + list, false));
            return;
        }
    }

    /** This version keeps the signatures of an archive in the same class. */
    private static boolean archive(ClassNode type) { return contents(type) && signatures(type); }

    /** The table has the manifest of each archive. */
    private static boolean manifest(ClassNode type) {
        String stream = "java/util/jar/JarInputStream", manifest = "java/util/jar/Manifest";
        int edited = 0;
        for (var method : type.methods) for (var start : calls(method, stream, "<init>")) {
            if (!(start.getPrevious() instanceof MethodInsnNode open) || !open.owner.equals("java/nio/file/Files") || !open.name.equals("newInputStream")
                || !unmade(method, open, start, stream)) return false;
            method.instructions.set(open, new MethodInsnNode(INVOKESTATIC, SIGNATURES, "read", open.desc.replace("java/io/InputStream", stream), false));
            for (var copy : calls(method, manifest, "<init>")) if (copy.desc.equals("(L" + manifest + ";)V")) {
                if (!(copy.getPrevious() instanceof MethodInsnNode get) || !get.owner.equals(stream) || !unmade(method, get, copy, manifest)) return false;
                method.instructions.insert(get, new MethodInsnNode(INVOKESTATIC, SIGNATURES, "copy", "(L" + manifest + ";)L" + manifest + ";", false));
                edited++;
            }
        }
        return edited == 1;
    }

    /** Removes what makes an object of this type around a value, which stays. */
    private static boolean unmade(MethodNode method, AbstractInsnNode value, AbstractInsnNode made, String type) {
        AbstractInsnNode copy = value;
        while (copy != null && copy.getOpcode() != DUP) copy = copy.getPrevious();
        if (copy == null || !(copy.getPrevious() instanceof TypeInsnNode create) || create.getOpcode() != NEW || !create.desc.equals(type)) return false;
        for (var gone : List.of(create, copy, made)) method.instructions.remove(gone);
        return true;
    }

    /** What the loader keeps of a signature. It asks the table about a class first and reads the archive for everything else. */
    private static boolean signatures(ClassNode type) {
        String signers = "[Ljava/security/CodeSigner;", object = "Ljava/lang/Object;", text = "Ljava/lang/String;";
        var kept = Set.of("pendingSigners", "verifiedSigners", "statusData");
        int read = 0, asked = 0;
        for (var method : type.methods) {
            var reads = calls(method, JARS + "SecureJarVerifier", "getJarVerifier");
            for (var verifier : reads) {
                for (var node : List.of(new InsnNode(DUP), new VarInsnNode(ALOAD, 0), new MethodInsnNode(INVOKESTATIC, SIGNATURES, "keep", "(" + object + object + ")V", false)))
                    method.instructions.insertBefore(verifier, node);
                read++;
            }
            boolean uses = Arrays.stream(method.instructions.toArray()).anyMatch(node -> node instanceof FieldInsnNode field && field.getOpcode() == GETFIELD && field.owner.equals(type.name) && kept.contains(field.name));
            if (!uses || !reads.isEmpty() || method.name.equals("<init>") || (method.access & ACC_STATIC) != 0) continue;
            var start = new InsnList();
            var own = new LabelNode();
            if (method.name.equals("verifyAndGetSigners") && method.desc.endsWith(text + "[B)" + signers)) {
                int file = Type.getArgumentTypes(method.desc).length - 1;
                for (var node : List.of(new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, file), new VarInsnNode(ALOAD, file + 1),
                    new MethodInsnNode(INVOKESTATIC, SIGNATURES, "knows", "(" + object + text + "[B)Z", false), new JumpInsnNode(IFEQ, own),
                    new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, file), new MethodInsnNode(INVOKESTATIC, SIGNATURES, "of", "(" + object + text + ")" + signers, false),
                    new InsnNode(ARETURN), own, new FrameNode(F_SAME, 0, null, 0, null))) start.add(node);
                asked++;
            }
            start.add(new VarInsnNode(ALOAD, 0));
            start.add(new MethodInsnNode(INVOKESTATIC, SIGNATURES, "need", "(" + object + ")V", false));
            method.instructions.insert(start);
        }
        return read == 1 && asked == 1;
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
        unless(transform.get(0).instructions, IFEQ, null, List.of(new VarInsnNode(ALOAD, 1), new MethodInsnNode(INVOKESTATIC, LOAD + "Jars", "leaves", "([B)Z", false)),
            new VarInsnNode(ALOAD, 1), new InsnNode(ARETURN));
        return true;
    }

    /** Every class sends this loader through the files of all mods, only to find what the table replaces. */
    private static boolean classes(ClassNode type) {
        String text = "Ljava/lang/String;", asks = "(" + text + "Ljava/util/function/Function;" + text + ")";
        var find = type.methods.stream().filter(method -> method.name.equals("findClass") && method.desc.startsWith(asks)).toList();
        if (find.size() != 1) return false;
        var original = find.get(0);
        var method = new MethodNode(original.access, original.name, original.desc, null, original.exceptions.toArray(String[]::new));
        var result = Type.getReturnType(method.desc);
        if (!List.of("[B", "Ljava/util/Map$Entry;").contains(result.getDescriptor())) return false;
        original.name = "axial$findClass";
        original.access = original.access & ~(ACC_PUBLIC | ACC_PROTECTED) | ACC_PRIVATE | ACC_SYNTHETIC;
        var own = new Label();
        method.visitVarInsn(ALOAD, 1);
        method.visitVarInsn(ALOAD, 3);
        method.visitMethodInsn(INVOKESTATIC, LOAD + "Jars", result.getSort() == Type.ARRAY ? "bytes" : "entry", "(" + text + text + ")" + result, false);
        method.visitInsn(DUP);
        method.visitJumpInsn(IFNULL, own);
        method.visitInsn(ARETURN);
        method.visitLabel(own);
        method.visitFrame(F_SAME1, 0, null, 1, new Object[]{result.getInternalName()});
        method.visitInsn(POP);
        for (int slot : new int[]{0, 1, 2, 3}) method.visitVarInsn(ALOAD, slot);
        method.visitMethodInsn(INVOKESPECIAL, type.name, original.name, original.desc, false);
        method.visitVarInsn(ALOAD, 1);
        method.visitVarInsn(ALOAD, 3);
        method.visitMethodInsn(INVOKESTATIC, LOAD + "Jars", "found", "(" + result + text + text + ")" + result, false);
        method.visitInsn(ARETURN);
        type.methods.add(method);
        return true;
    }

    private static boolean launcher(ClassNode type) {
        var main = type.methods.stream().filter(method -> method.name.equals("main") && method.desc.equals("([Ljava/lang/String;)V")).toList();
        if (main.size() != 1) return false;
        main.get(0).instructions.insert(new MethodInsnNode(INVOKESTATIC, LOAD + "Jars", "enter", "()V", false));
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
