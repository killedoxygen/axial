package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.nio.ByteBuffer;
import java.util.HashMap;

/**
 * One untouched SPIR-V copy per stage in the first reload. Creating a module changes its input, so
 * each request gets its own copy.
 */
public final class Shaders {
    private static final class Stage {
        final String id, text;
        final Object type, defines;
        Stage(String id, String text, Object type, Object defines) {
            this.id = id;
            this.text = text;
            this.type = type;
            this.defines = defines;
        }
        @Override public int hashCode() { return java.util.Objects.hash(id, text, type, defines); }
        @Override public boolean equals(Object other) {
            if (!(other instanceof Stage)) return false;
            Stage stage = (Stage) other;
            return id.equals(stage.id) && text.equals(stage.text)
                && java.util.Objects.equals(type, stage.type) && java.util.Objects.equals(defines, stage.defines);
        }
    }
    private final HashMap<Stage, byte[]> programs = new HashMap<>();
    private final Object compiler, source, device;
    private int remaining = 4 << 20;
    private int hits;

    Shaders(Object compiler, Object source, Object device) {
        this.compiler = compiler;
        this.source = source;
        this.device = device;
    }

    boolean serves(Object compiler, Object source, Object device) {
        return this.compiler == compiler && this.source == source && this.device == device;
    }

    private synchronized byte[] lookup(Stage key) {
        byte[] bytes = programs.get(key);
        if (bytes != null) hits++;
        return bytes;
    }

    private synchronized void record(Stage key, ByteBuffer code) {
        int length = code.remaining();
        long cost = length + 2L * (key.text.length() + key.id.length()) + 256;
        if (cost > remaining || programs.size() == 256 || programs.containsKey(key)) return;
        byte[] bytes = new byte[length];
        code.duplicate().get(bytes);
        programs.put(key, bytes);
        remaining -= (int) cost;
    }

    synchronized int hits() { return hits; }

    /** Only a source whose text can't change answers again. */
    public static ByteBuffer compile(Object compiler, String id, String text, Object type, Object defines, Object source,
            Object device, Class<?> immutable, MethodHandle allocate, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null || source.getClass() != immutable)
            return (ByteBuffer) original.invoke(compiler, id, text, type, defines, source, device);
        Shaders batch = reload.shaders(compiler, source, device);
        Stage key = new Stage(id, text, type, defines);
        byte[] bytes = batch.lookup(key);
        if (bytes != null) {
            ByteBuffer copy = (ByteBuffer) allocate.invokeExact(bytes.length);
            copy.put(bytes).flip();
            return copy;
        }
        ByteBuffer code = (ByteBuffer) original.invoke(compiler, id, text, type, defines, source, device);
        batch.record(key, code);
        return code;
    }
}
