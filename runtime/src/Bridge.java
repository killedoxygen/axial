package axial;

import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.security.MessageDigest;
import java.security.ProtectionDomain;
import java.util.concurrent.atomic.AtomicInteger;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassWriter;

/** Only present for a launcher-verified vanilla target. No game classes load in premain. */
public final class Bridge implements ClassFileTransformer {
    private final Target game;
    private final Instrumentation instrumentation;
    private final AtomicInteger remaining;

    public static void premain(String version, Instrumentation instrumentation) {
        long start = System.nanoTime();
        try {
            String java = System.getProperty("java.specification.version");
            Target game = Target.select(version, java.equals("1.8") ? 8 : Integer.parseInt(java));
            if (game == null) return;
            Minecraft.client = new Minecraft(game, start);
            instrumentation.addTransformer(new Bridge(instrumentation, game));
            if (game.named) {
                try { Preparation.start(); } catch (RuntimeException | LinkageError ignored) {}
            }
        } catch (Exception | LinkageError unavailable) {
            Minecraft.client = null;
            System.err.println("Axial runtime unavailable");
        }
    }

    private Bridge(Instrumentation instrumentation, Target game) {
        this.game = game;
        this.instrumentation = instrumentation;
        remaining = new AtomicInteger(game.classes.size());
    }

    @Override public byte[] transform(ClassLoader loader, String name, Class<?> previous,
                                     ProtectionDomain domain, byte[] bytes) {
        if (name == null || previous != null || loader == null) return null;
        Target.Patch patch = game.classes.get(name);
        if (patch == null || !accepts(loader)) return null;
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(bytes);
            for (int i = 0; i < digest.length; i++) {
                int offset = 2 * i;
                if ((digest[i] & 255) != Integer.parseInt(patch.digest.substring(offset, offset + 2), 16)) return null;
            }
            ClassReader input = new ClassReader(bytes);
            ClassWriter output = new ClassWriter(input, ClassWriter.COMPUTE_MAXS);
            Adapter hooks = Adapter.forClass(output, name, game, patch.hook);
            input.accept(hooks, ClassReader.EXPAND_FRAMES);
            if (!hooks.complete()) return null;
            // LaunchWrapper isolates the game. Delegate only our own package to the agent loader.
            if (game.wrapper) loader.getClass().getMethod("addClassLoaderExclusion", String.class)
                .invoke(loader, "axial.");
            return output.toByteArray();
        } catch (Exception | LinkageError unavailable) {
            return null;
        } finally {
            if (remaining.decrementAndGet() == 0) instrumentation.removeTransformer(this);
        }
    }

    private boolean accepts(ClassLoader loader) {
        ClassLoader system = ClassLoader.getSystemClassLoader();
        if (!game.wrapper) return loader == system;
        return loader.getClass().getClassLoader() == system
            && loader.getClass().getName().equals("net.minecraft.launchwrapper.LaunchClassLoader");
    }
}
