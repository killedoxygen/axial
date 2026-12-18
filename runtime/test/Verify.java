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
import java.security.ProtectionDomain;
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
                Target.Patch patch = Bridge.game.classes.get(name);
                if (patch == null) return null;
                if (patch.hook == Target.Hook.LOAD) {
                    if (reloadOrder(bytes)) changed.add(name);
                } else {
                    String marker = patch.hook == Target.Hook.RESOURCE ? "(Ljava/io/Reader;I)V"
                        : patch.hook == Target.Hook.PARENTS ? "java/util/IdentityHashMap" : "axial/";
                    if (new String(bytes, StandardCharsets.ISO_8859_1).contains(marker)) changed.add(name);
                }
                return null;
            }
        });
    }

    private static boolean reloadOrder(byte[] bytes) {
        ClassNode client = new ClassNode();
        new ClassReader(bytes).accept(client, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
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

    public static void main(String[] args) throws Exception {
        Target game = Bridge.game;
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
            if (hook == Target.Hook.RESOURCE) readResource(type);
            if (hook == Target.Hook.FONT && game.fonts.unwrap != null) {
                Class<?> entry = Class.forName(game.fonts.unwrap.getOwner().replace('/', '.'), false, loader);
                MethodType signature = MethodType.fromMethodDescriptorString(game.fonts.unwrap.getDesc(), loader);
                MethodHandles.publicLookup().findVirtual(entry, game.fonts.unwrap.getName(), signature);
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
        java.lang.reflect.Constructor<Menu> menu = Menu.class.getDeclaredConstructor(long.class, ClassLoader.class);
        menu.setAccessible(true);
        menu.newInstance(1L, loader);
        System.out.println("VERIFIED " + changed.size());
    }
}
