package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.nio.ByteBuffer;
import java.util.HashMap;

/** One pristine SPIR-V copy per stage in the first reload. Device modules mutate their inputs. */
public final class Shaders {
    private record Stage(String id, String text, Object type, Object defines) {}
    private final HashMap<Stage, byte[]> programs = new HashMap<>();
    private final Object compiler, source, device;
    private int remaining = 4 << 20;
    private int hits;

    Shaders(Object compiler, Object source, Object device) {
        this.compiler = compiler;
        this.source = source;
        this.device = device;
    }

    private synchronized byte[] lookup(Stage key) {
        var bytes = programs.get(key);
        if (bytes != null) hits++;
        return bytes;
    }

    private synchronized void record(Stage key, ByteBuffer code) {
        int length = code.remaining();
        long cost = length + 2L * (key.text.length() + key.id.length()) + 256;
        if (cost > remaining || programs.size() == 256 || programs.containsKey(key)) return;
        byte[] bytes = new byte[length];
        code.get(code.position(), bytes);
        programs.put(key, bytes);
        remaining -= (int) cost;
    }

    synchronized int hits() { return hits; }

    public static ByteBuffer compile(Object compiler, String id, String text, Object type, Object defines,
            Object source, Object device, MethodHandle original, MethodHandle allocate) throws Throwable {
        var reload = Preparation.active;
        if (reload == null || !source.getClass().getName().equals("net.minecraft.client.renderer.ShaderManager$Configs"))
            return (ByteBuffer) original.invoke(compiler, id, text, type, defines, source, device);
        var batch = reload.shaders(compiler, source, device);
        if (compiler != batch.compiler || source != batch.source || device != batch.device)
            return (ByteBuffer) original.invoke(compiler, id, text, type, defines, source, device);
        var key = new Stage(id, text, type, defines);
        byte[] bytes = batch.lookup(key);
        if (bytes != null) {
            ByteBuffer copy = (ByteBuffer) allocate.invokeExact(bytes.length);
            return copy.put(bytes).flip();
        }
        var code = (ByteBuffer) original.invoke(compiler, id, text, type, defines, source, device);
        batch.record(key, code);
        return code;
    }
}
