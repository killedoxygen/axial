package axial;

import java.io.BufferedReader;
import java.io.ByteArrayInputStream;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.lang.reflect.Field;
import java.lang.reflect.Proxy;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.ProtectionDomain;
import java.util.AbstractMap;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import axial.runtime.asm.ClassReader;
import axial.runtime.asm.tree.*;

/** A second, test-only agent sees the bytes the JVM actually receives. */
public final class Verify {
    private static final Set<String> changed = new HashSet<>();

    public static void premain(String args, Instrumentation instrumentation) {
        instrumentation.addTransformer(new ClassFileTransformer() {
            @Override public byte[] transform(ClassLoader loader, String name, Class<?> previous,
                                             ProtectionDomain domain, byte[] bytes) {
                Target.Patch patch = Minecraft.current().target.classes.get(name);
                if (patch == null) return null;
                if (patch.hook == Target.Hook.LOAD || patch.hook == Target.Hook.CLIENT) {
                    if (clientHooks(bytes, patch.hook)) changed.add(name);
                } else {
                    String marker = patch.hook == Target.Hook.RESOURCE ? "(Ljava/io/Reader;I)V"
                        : patch.hook == Target.Hook.PARENTS ? "java/util/IdentityHashMap" : "axial/";
                    if (new String(bytes, StandardCharsets.ISO_8859_1).contains(marker)) changed.add(name);
                }
                return null;
            }
        });
    }

    private static boolean clientHooks(byte[] bytes, Target.Hook hook) {
        ClassNode client = new ClassNode();
        new ClassReader(bytes).accept(client, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        int frames = 0, ticks = 0;
        for (MethodNode method : client.methods) {
            for (AbstractInsnNode node : method.instructions) {
                if (node instanceof InvokeDynamicInsnNode) {
                    InvokeDynamicInsnNode call = (InvokeDynamicInsnNode) node;
                    if (call.bsm.getOwner().equals("axial/Minecraft") && call.bsm.getName().equals("linkFrame")) frames++;
                } else if (node instanceof MethodInsnNode) {
                    MethodInsnNode call = (MethodInsnNode) node;
                    if (call.owner.equals("axial/Minecraft") && call.name.equals("tick")) ticks++;
                }
            }
        }
        boolean diagnostics = "1".equals(System.getenv("AXIAL_GAMEPLAY_DIAGNOSTICS"));
        if (frames != 1 || (diagnostics ? ticks < 2 : ticks != 0)) return false;
        if (hook == Target.Hook.CLIENT) return true;
        for (MethodNode method : client.methods) {
            if (!method.name.equals("<init>")) continue;
            List<String> calls = new ArrayList<>();
            for (AbstractInsnNode node : method.instructions) {
                if (!(node instanceof MethodInsnNode)) continue;
                String name = ((MethodInsnNode) node).name;
                switch (name) {
                    case "registerPanoramaTextures": case "createReload": case "checkStatus": case "setScreen":
                        calls.add(name);
                }
            }
            return calls.equals(Arrays.asList(
                "registerPanoramaTextures", "createReload", "checkStatus", "setScreen",
                "checkStatus", "registerPanoramaTextures", "setScreen", "createReload"));
        }
        return false;
    }

    private static Field field(Class<?> owner, String name, String descriptor) throws Exception {
        for (Class<?> type = owner; type != null; type = type.getSuperclass()) {
            for (Field field : type.getDeclaredFields()) {
                if (field.getName().equals(name) && field.getType().getName().equals(descriptor)) return field;
            }
        }
        throw new NoSuchFieldException(name);
    }

    private static void readResource(Class<?> type) throws Exception {
        // Cross the reader boundary with a surrogate pair and a line longer than either buffer.
        String text = new String(new char[511]).replace('\0', 'x') + "\ud83c\udf31\r\n"
            + new String(new char[9000]).replace('\0', '\u03bb');
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        for (java.lang.reflect.Constructor<?> constructor : type.getConstructors()) {
            if (constructor.getParameterCount() != 2) continue;
            Class<?> supplier = constructor.getParameterTypes()[1];
            Object stream = Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{supplier},
                (proxy, method, args) -> new ByteArrayInputStream(bytes));
            Object resource = constructor.newInstance(null, stream);
            for (java.lang.reflect.Method method : type.getDeclaredMethods()) {
                if (method.getReturnType() != BufferedReader.class || method.getParameterCount() != 0) continue;
                try (BufferedReader reader = (BufferedReader) method.invoke(resource)) {
                    if (!reader.readLine().equals(text.substring(0, 513))) throw new AssertionError("UTF-8");
                    reader.mark(10000);
                    reader.readLine();
                    reader.reset();
                    if (!reader.readLine().equals(text.substring(515)) || reader.read() != -1)
                        throw new AssertionError("Resource truncated");
                    return;
                }
            }
        }
        throw new AssertionError("Missing resource reader");
    }

    private static void model(Class<?> manager) throws Exception {
        Class<?> type = Class.forName("net.minecraft.client.resources.model.cuboid.CuboidModel");
        Class<?> supplier = Class.forName("net.minecraft.server.packs.resources.IoSupplier");
        java.lang.reflect.Constructor<?> resource = Class.forName("net.minecraft.server.packs.resources.Resource")
            .getConstructor(Class.forName("net.minecraft.server.packs.PackResources"), supplier);
        java.lang.reflect.Method parse = Class.forName("net.minecraft.resources.Identifier").getMethod("parse", String.class);
        java.lang.reflect.Method read = type.getMethod("fromStream", java.io.Reader.class);
        java.lang.reflect.Method load = manager.getDeclaredMethod("lambda$loadBlockModels$2", java.util.Map.Entry.class);
        load.setAccessible(true);
        java.lang.reflect.Method second = load.getReturnType().getMethod("getSecond");
        Path client = java.nio.file.Paths.get(type.getProtectionDomain().getCodeSource().getLocation().toURI());
        Preparation.active = new Preparation();
        int count = 0;
        try (java.nio.file.FileSystem jar = FileSystems.newFileSystem(client, type.getClassLoader());
             java.util.stream.Stream<Path> paths = PackIndex.find(jar.getPath("/assets/minecraft/models"),
                 Integer.MAX_VALUE, (path, attr) -> attr.isRegularFile() && path.toString().endsWith(".json"),
                 new java.nio.file.FileVisitOption[0], type)) {
            for (Path path : (Iterable<Path>) paths::iterator) {
                Object file = parse.invoke(null, jar.getPath("/assets/minecraft").relativize(path).toString());
                Object expected;
                try (java.io.Reader reader = Files.newBufferedReader(path)) {
                    expected = read.invoke(null, reader);
                }
                int[] opens = {0};
                Object source = Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{supplier}, (proxy, m, args) -> {
                    opens[0]++;
                    return Files.newInputStream(path);
                });
                Object entry = new AbstractMap.SimpleImmutableEntry<>(file, resource.newInstance(null, source));
                if (count++ == 0) Preparation.active.put(new Preparation.Key(Preparation.Kind.MODEL,
                    path.toString().getBytes(StandardCharsets.UTF_8)), new byte[]{-1});
                Object previous = null;
                for (int pass = 0; pass < 2; pass++) {
                    PackIndex.track(source, path);
                    Object actual = second.invoke(load.invoke(null, entry));
                    if (opens[0] != 1 || previous == actual || !expected.equals(actual))
                        throw new AssertionError("Model graph mismatch " + path + " pass " + pass);
                    previous = actual;
                }
                // Without the exact supplier binding, even the same ID must reopen.
                if (count == 1 && (load.invoke(null, entry) == null || opens[0] != 2))
                    throw new AssertionError("Untracked model reused");
            }
        } finally {
            Preparation.finish();
        }
        if (count < 1000) throw new AssertionError("Missing bundled models");
    }

    private static void glyphs(Class<?> provider) throws Exception {
        Class<?> output = Class.forName(provider.getName() + "$ReaderOutput");
        Class<?> lines = Class.forName(provider.getName() + "$LineData");
        java.lang.reflect.Method read = provider.getDeclaredMethod("readFromStream", java.io.InputStream.class, output);
        java.lang.reflect.Method width = lines.getDeclaredMethod("bitWidth");
        java.lang.reflect.Method line = lines.getDeclaredMethod("line", int.class);
        read.setAccessible(true);
        width.setAccessible(true);
        line.setAccessible(true);
        StringBuilder text = new StringBuilder();
        for (int bytes = 1; bytes <= 4; bytes++) {
            text.append("004").append(bytes).append(':');
            for (int i = 0; i < bytes * 32; i++) text.append("80CFED54976132BA".charAt(i % 16));
            text.append('\n');
        }
        byte[] data = text.toString().getBytes(StandardCharsets.US_ASCII);
        List<Integer> reference = null;
        for (int pass = 0; pass < 3; pass++) {
            if (pass == 1) Preparation.active = new Preparation();
            List<Integer> sample = new ArrayList<>();
            Object sink = Proxy.newProxyInstance(provider.getClassLoader(), new Class<?>[]{output}, (obj, method, args) -> {
                sample.add((Integer) args[0]);
                sample.add((Integer) width.invoke(args[1]));
                for (int i = 0; i < 16; i++) sample.add((Integer) line.invoke(args[1], i));
                return null;
            });
            read.invoke(null, new ByteArrayInputStream(data), sink);
            if (sample.size() != 72 || (reference != null && !reference.equals(sample)))
                throw new AssertionError("Unihex mismatch");
            reference = sample;
        }
        if (Preparation.active.get(new Preparation.Key(Preparation.Kind.FONT, data)) == null)
            throw new AssertionError("Missing glyphs");
        Preparation.finish();
    }

    public static void main(String[] args) throws Exception {
        Target game = Minecraft.current().target;
        ClassLoader loader = ClassLoader.getSystemClassLoader();
        if (game.wrapper) {
            URL[] urls = ((URLClassLoader) loader).getURLs();
            loader = (ClassLoader) Class.forName("net.minecraft.launchwrapper.LaunchClassLoader")
                .getConstructor(URL[].class).newInstance((Object) urls);
        }
        if (game.screen.cursor) {
            Class<?> graphics = Class.forName(game.screen.graphics.replace('/', '.'), false, loader);
            for (String coord : new String[]{"mouseX", "mouseY"}) {
                if (graphics.getMethod(coord).getReturnType() != int.class) throw new AssertionError(coord);
            }
        }
        for (String name : game.classes.keySet()) {
            Class<?> type = Class.forName(name.replace('/', '.'), false, loader);
            type.getDeclaredMethods();
            Target.Hook hook = game.classes.get(name).hook;
            if (hook == Target.Hook.CLIENT || hook == Target.Hook.LOAD) new Gameplay.View(type, game.gameplay);
            if (hook == Target.Hook.RESOURCE) readResource(type);
            if (game.named && hook == Target.Hook.ROOTS) model(type);
            if (game.named && hook == Target.Hook.UNIHEX) glyphs(type);
            if (hook == Target.Hook.FONT && game.fonts.conditional != null) {
                Class<?> entry = Class.forName(game.fonts.conditional.replace('/', '.'), false, loader);
                MethodType signature = MethodType.fromMethodDescriptorString("()L" + game.fonts.provider + ";", loader);
                MethodHandles.publicLookup().findVirtual(entry, game.named ? "provider" : "a", signature);
            }
            if (hook == Target.Hook.OVERLAY) field(type, game.fadeIn, "boolean");
            if (hook == Target.Hook.TITLE || hook == Target.Hook.PAUSE) {
                field(type, game.screen.fontField, game.screen.font.replace('/', '.'));
                if (hook == Target.Hook.PAUSE && game.screen.visible != null)
                    field(type, game.screen.visible, "boolean");
            }
        }
        if (!changed.equals(game.classes.keySet())) throw new AssertionError("Missing transformation " + changed);
        if (Class.forName("axial.Menu", false, loader) != Menu.class) throw new AssertionError("Duplicate agent");
        Drawing drawing = Drawing.create(loader);
        if (!game.wrapper) verifyDrawing(drawing, loader);
        if (!Minecraft.current().version.equals(game.version)) throw new AssertionError("Wrong release");
        System.out.println("VERIFIED " + changed.size());
    }

    // JVM verification can leave symbolic calls unresolved until the first frame.
    private static void verifyDrawing(Drawing drawing, ClassLoader loader) throws Exception {
        Class<?> adapter = drawing.getClass();
        ClassNode node = new ClassNode();
        try (java.io.InputStream in = adapter.getResourceAsStream(adapter.getSimpleName() + ".class")) {
            new ClassReader(in).accept(node, 0);
        }
        int resolved = 0;
        for (MethodNode method : node.methods) {
            for (AbstractInsnNode instruction : method.instructions) {
                if (!(instruction instanceof MethodInsnNode)) continue;
                MethodInsnNode call = (MethodInsnNode) instruction;
                if (call.name.equals("<init>")) continue;
                Class<?> owner = Class.forName(call.owner.replace('/', '.'), false, loader);
                MethodType type = MethodType.fromMethodDescriptorString(call.desc, loader);
                if (call.getOpcode() == axial.runtime.asm.Opcodes.INVOKESTATIC)
                    MethodHandles.publicLookup().findStatic(owner, call.name, type);
                else MethodHandles.publicLookup().findVirtual(owner, call.name, type);
                resolved++;
            }
        }
        if (resolved != 2) throw new AssertionError("Incomplete drawing adapter");
    }
}
