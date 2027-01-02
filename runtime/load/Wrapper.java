package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.util.*;
import net.minecraft.launchwrapper.*;

/**
 * LaunchWrapper, where it is about to enter the game. Everything that ran before stays on its own path. Nothing loads
 * ahead here: mods still add Mixin configs and transformers later, and this loader takes one class at a time anyway.
 */
public final class Wrapper {
    private static LaunchClassLoader game;
    private static int ready;

    private Wrapper() {}

    public static void enter(LaunchClassLoader loader) {
        List<IClassTransformer> all = loader.getTransformers();
        boolean mixin = false;
        for (IClassTransformer transformer : all) {
            String name = transformer.getClass().getName();
            mixin |= name.startsWith("org.spongepowered.asm.mixin.transformer.");
            Decisions.transformers.add(name);
        }
        Decisions.mixins = mixin ? loader : null;
        ready = all.size();
        game = loader;
        if (Table.linking()) link(loader);
    }

    public static byte[] get(String name) {
        byte[] bytes = game == null ? null : Table.get(name);
        if (bytes == null) return null;
        // Mods can register transformers after the game started. Those have not seen this class.
        List<IClassTransformer> all = game.getTransformers();
        for (int i = ready; i < all.size(); i++) bytes = all.get(i).transform(name, name, bytes);
        return bytes;
    }

    public static byte[] put(byte[] bytes, String name) { return game == null ? bytes : Table.put(bytes, name); }

    private static Method method(String name, Class<?>... types) throws NoSuchMethodException {
        Method method = LaunchClassLoader.class.getDeclaredMethod(name, types);
        method.setAccessible(true);
        return method;
    }

    @SuppressWarnings("unchecked")
    private static Set<String> prefixes(LaunchClassLoader loader, String name) throws ReflectiveOperationException {
        Field field = LaunchClassLoader.class.getDeclaredField(name);
        field.setAccessible(true);
        return (Set<String>) field.get(loader);
    }

    private static void link(LaunchClassLoader loader) {
        try {
            Link.bind();
            // The game itself adds the other mods later.
            Set<File> folders = new HashSet<>();
            for (String folder : System.getProperty("axial.mods", "").split(File.pathSeparator)) {
                folders.add(new File(folder));
                File[] files = new File(folder).listFiles();
                if (files != null) for (File file : files) if (file.getName().endsWith(".jar") || file.getName().endsWith(".zip")) loader.addURL(file.toURI().toURL());
            }
            Set<String> mods = new LinkedHashSet<>();
            URL[] sources = loader.getSources().toArray(new URL[0]);
            Method named = method("transformName", String.class), original = method("untransformName", String.class),
                run = method("runTransformers", String.class, String.class, byte[].class);
            Set<String> excluded = prefixes(loader, "classLoaderExceptions"), untouched = prefixes(loader, "transformerExceptions"), names = new LinkedHashSet<>();
            for (URL source : new LinkedHashSet<>(Arrays.asList(sources))) {
                File file = Link.file(source);
                if (file == null) continue;
                Link.requireBound(file.toPath());
                if (source.getProtocol().equals("file") && file.isFile()) Link.archive(file, folders.contains(file.getParentFile()) ? mods : names);
            }
            Link link = new Link();
            Link.Transform bytes = name -> {
                if (starts(name, excluded) || starts(name, untouched)) return null;
                String stored = (String) original.invoke(loader, name);
                byte[] found = loader.getClassBytes(stored);
                if (Link.game(name)) link.original = unmodded(loader.getTransformers(), stored, name, found);
                return (byte[]) run.invoke(loader, stored, name, found);
            };
            // This loader takes one class at a time, under its own lock.
            names.addAll(mods);
            for (String name : names) {
                if (!starts(name, excluded) && !starts(name, untouched)) synchronized (loader) {
                    link.add((String) named.invoke(loader, name), bytes, false, Link.UNSIGNED);
                } else if (mods.contains(name)) link.aside(name, loader.getClassBytes(name));
            }
            link.finish(bytes, loader);
            Link.end(null);
        } catch (Throwable failure) {
            Link.end(failure);
        }
    }

    /** A class of the game as Forge has it. Its archive lacks the patches of Forge and the names that mods use. */
    private static byte[] unmodded(List<IClassTransformer> all, String stored, String name, byte[] bytes) {
        for (IClassTransformer transformer : all)
            if (transformer.getClass().getName().matches("(net\\.minecraftforge|cpw\\.mods)\\.fml\\.common\\.asm\\.transformers\\.(Patching|Deobfuscation)Transformer")) bytes = transformer.transform(stored, name, bytes);
        return bytes;
    }

    private static boolean starts(String name, Set<String> prefixes) {
        for (String prefix : prefixes) if (name.startsWith(prefix)) return true;
        return false;
    }
}
