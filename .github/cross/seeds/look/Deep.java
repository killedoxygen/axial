package look;

import java.io.PrintWriter;
import java.lang.reflect.*;
import java.util.*;

/** One number for everything that an object holds, down to the plain values. Names, not identities, stand for things that the game registers. */
final class Deep {
    static final class Hash {
        long h = 0x9E3779B97F4A7C15L;
        Hash add(long v) { h = (h ^ v) * 0xBF58476D1CE4E5B9L; h ^= h >>> 29; return this; }
        Hash add(CharSequence s) { add(s.length()); for (int i = 0; i < s.length(); i++) add(s.charAt(i)); return this; }
        Hash add(int[] a) { add(a.length); for (int v : a) add(v); return this; }
        Hash add(byte[] a) { add(a.length); for (byte v : a) add(v); return this; }
        @Override public String toString() { return Long.toHexString(h); }
    }

    final Map<Object, String> names = new IdentityHashMap<>();
    private final Map<Object, Long> known = new IdentityHashMap<>();
    private final Set<Object> open = Collections.newSetFromMap(new IdentityHashMap<>());
    private final Map<Class<?>, List<Field>> fields = new HashMap<>();
    private final Map<Object, Long> images = new IdentityHashMap<>();
    private Method bytes;

    static long text(CharSequence s) { return new Hash().add(s).h; }

    /** Content of a picture in memory. */
    long image(Object image) throws Exception {
        Long found = images.get(image);
        if (found != null) return found;
        long at = G.f("NativeImage.pixels").getLong(image), size = G.f("NativeImage.size").getLong(image);
        Hash hash = new Hash().add(G.f("NativeImage.width").getInt(image)).add(G.f("NativeImage.height").getInt(image)).add(String.valueOf(G.get(image, "NativeImage.format")));
        if (at == 0) hash.add("closed");
        else {
            if (bytes == null) bytes = Class.forName("org.lwjgl.system.MemoryUtil", true, G.loader).getMethod("memByteBuffer", long.class, int.class);
            java.nio.ByteBuffer buffer = (java.nio.ByteBuffer) bytes.invoke(null, at, (int) size);
            while (buffer.remaining() >= 8) hash.add(buffer.getLong());
            while (buffer.hasRemaining()) hash.add(buffer.get());
        }
        images.put(image, hash.h);
        return hash.h;
    }

    /** Every step down with its number, to find what makes two starts differ. */
    PrintWriter trace;
    private int depth;

    long of(Object v) throws Exception {
        if (trace == null) return number(v);
        depth++;
        long number;
        try { number = number(v); }
        finally { depth--; }
        if (depth < 40) for (int i = 0; i < depth; i++) trace.print(' ');
        trace.println(Long.toHexString(number) + " " + (v == null ? "" : clean(v.getClass().getName())) + " " + (v instanceof CharSequence || v instanceof Number || v instanceof Enum ? v : ""));
        return number;
    }

    /** Forgets what it knows, so that the trace is complete. */
    long traced(Object v, PrintWriter to) throws Exception {
        Map<Object, Long> before = new IdentityHashMap<>(known);
        known.clear();
        trace = to;
        try { return of(v); }
        finally { trace = null; known.clear(); known.putAll(before); }
    }

    private long number(Object v) throws Exception {
        if (v == null) return 1;
        if (v instanceof CharSequence || v instanceof Number || v instanceof Boolean || v instanceof Character) return text(v.toString());
        if (v instanceof Enum) return text(((Enum<?>) v).name());
        String name = names.get(v);
        if (name != null) return text(name);
        Class<?> type = v.getClass();
        if (v instanceof Class) return text(clean(((Class<?>) v).getName()));
        if (G.is(v, "ResourceLocation") || G.is(v, "ResourceKey") || G.is(v, "TagKey") || G.is(v, "Component") || G.is(v, "StateHolder")) return text(v.toString().replaceAll("@[0-9a-f]{4,}", ""));
        if (G.is(v, "NativeImage")) return image(v);
        if (G.is(v, "TextureAtlasSprite")) return text(sprite(v));
        if (G.is(v, "ItemStack")) return new Hash().add(of(G.call(v, "ItemStack.getItem"))).add(((Number) G.call(v, "ItemStack.getCount")).intValue())
            .add(String.valueOf(G.any(v, "ItemStack.getTag", "ItemStack.getComponentsPatch"))).h;
        if (G.is(v, "Ingredient")) return of(G.get(v, "Ingredient.values"));
        if (G.is(v, "HolderSet$Named")) return text(String.valueOf(G.call(v, "HolderSet$Named.key")));
        if (G.is(v, "Holder")) {
            Object key = ((Optional<?>) G.call(v, "Holder.unwrapKey")).orElse(null);
            return key != null ? text(key.toString()) : of(G.call(v, "Holder.value"));
        }
        Long done = known.get(v);
        if (done != null) return done;
        if (!open.add(v)) return 2;
        long result;
        try { result = inside(v, type); }
        finally { open.remove(v); }
        known.put(v, result);
        return result;
    }

    static String sprite(Object sprite) throws Exception {
        return (G.has("SpriteContents") ? G.call(G.get(sprite, "TextureAtlasSprite.contents"), "SpriteContents.name") : G.call(sprite, "TextureAtlasSprite.getName"))
            + " " + G.get(sprite, "TextureAtlasSprite.x") + " " + G.get(sprite, "TextureAtlasSprite.y");
    }

    /** A generated class has another name in each start. */
    static String clean(String name) {
        return name.replaceAll("(\\$\\$Lambda|\\$axial\\$|\\$\\$FastClass|\\$\\$anon).*", "\\$generated").replaceAll("\\$\\$?[0-9a-f]{8,}.*", "\\$generated").replaceAll("__[A-Za-z]+_.*", "");
    }

    private long inside(Object v, Class<?> type) throws Exception {
        if (type.isArray()) {
            Hash hash = new Hash().add(Array.getLength(v));
            if (v instanceof int[]) return hash.add((int[]) v).h;
            if (v instanceof byte[]) return hash.add((byte[]) v).h;
            for (int i = 0; i < Array.getLength(v); i++) hash.add(of(Array.get(v, i)));
            return hash.h;
        }
        if (v instanceof Map) {
            long sum = ((Map<?, ?>) v).size();
            for (Map.Entry<?, ?> e : ((Map<?, ?>) v).entrySet()) sum += new Hash().add(of(e.getKey())).add(of(e.getValue())).h;
            return sum;
        }
        if (v instanceof Set) {
            long sum = ((Set<?>) v).size();
            for (Object e : (Set<?>) v) sum += new Hash().add(of(e)).h;
            return sum;
        }
        if (v instanceof Collection) {
            Hash hash = new Hash().add(((Collection<?>) v).size());
            for (Object e : (Collection<?>) v) hash.add(of(e));
            return hash.h;
        }
        if (v instanceof Optional) return new Hash().add(of(((Optional<?>) v).orElse(null))).h;
        String name = type.getName();
        if (name.startsWith("com.google.gson.")) return text(v.toString());
        if (name.startsWith("java.") || name.startsWith("jdk.") || name.startsWith("sun.")) {
            String text = v.toString();
            return text(text.contains("@") ? name : text);
        }
        if (name.startsWith("org.apache.logging") || name.startsWith("org.slf4j") || v instanceof ClassLoader || v instanceof Thread || G.is(v, "Level") || G.is(v, "Minecraft")
            || G.is(v, "MinecraftServer") || G.is(v, "Registry") || G.is(v, "TextureAtlas") || G.is(v, "ResourceManager")) return text(clean(name));
        Hash hash = new Hash().add(clean(name));
        for (Field field : fields(type)) hash.add(of(field.get(v)));
        return hash.h;
    }

    private List<Field> fields(Class<?> type) {
        return fields.computeIfAbsent(type, t -> {
            List<Field> all = new ArrayList<>();
            for (; t != null && t != Object.class; t = t.getSuperclass()) for (Field field : t.getDeclaredFields()) {
                if (Modifier.isStatic(field.getModifiers()) || field.getName().contains("axial$") || field.getName().startsWith("this$") || field.getName().equals("hashCode") || field.getName().equals("hash")) continue;
                try { field.setAccessible(true); all.add(field); }
                catch (RuntimeException closed) { /* A part of Java. */ }
            }
            all.sort(Comparator.comparing(Field::getName));
            return all;
        });
    }
}
