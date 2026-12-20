package bench;

import com.mojang.blaze3d.platform.InputConstants;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.ProtectionDomain;
import net.minecraft.client.Minecraft;
import net.minecraft.client.gui.components.Button;
import net.minecraft.client.gui.screens.TitleScreen;
import net.minecraft.client.gui.screens.options.OptionsScreen;
import net.minecraft.client.gui.screens.worldselection.SelectWorldScreen;
import net.minecraft.client.gui.screens.worldselection.WorldSelectionList;
import net.minecraft.client.input.MouseButtonEvent;
import net.minecraft.client.input.MouseButtonInfo;
import net.minecraft.network.chat.Component;
import org.objectweb.asm.*;
import static org.objectweb.asm.Opcodes.*;

/** Test-only observer for 26.4.1. The same probe runs after the bridge or alone. */
public final class Play implements ClassFileTransformer {
    public static void premain(String args, Instrumentation instrumentation) {
        instrumentation.addTransformer(new Play());
    }

    @Override public byte[] transform(ClassLoader loader, String name, Class<?> previous,
                                     ProtectionDomain domain, byte[] bytes) {
        boolean client = "net/minecraft/client/Minecraft".equals(name);
        if (!client && !"net/minecraft/server/MinecraftServer".equals(name)) return null;
        ClassReader input = new ClassReader(bytes);
        ClassWriter output = new ClassWriter(input, ClassWriter.COMPUTE_MAXS);
        input.accept(new ClassVisitor(ASM9, output) {
            @Override public MethodVisitor visitMethod(int flags, String id, String type, String signature, String[] errors) {
                MethodVisitor out = super.visitMethod(flags, id, type, signature, errors);
                if (!id.equals(client ? "renderFrame" : "tickServer")) return out;
                return new MethodVisitor(ASM9, out) {
                    @Override public void visitMethodInsn(int op, String owner, String method, String desc, boolean itf) {
                        super.visitMethodInsn(op, owner, method, desc, itf);
                        if (client && owner.endsWith("/GpuSurface") && method.equals("present") && desc.equals("()V")) {
                            out.visitVarInsn(ALOAD, 0);
                            out.visitMethodInsn(INVOKESTATIC, "bench/Play$Client", "presented", "(Ljava/lang/Object;)V", false);
                        }
                    }

                    @Override public void visitInsn(int op) {
                        if (!client && op == LASTORE) {
                            out.visitInsn(DUP2);
                            out.visitMethodInsn(INVOKESTATIC, "bench/Play", "tick", "(J)V", false);
                        }
                        super.visitInsn(op);
                    }
                };
            }
        }, 0);
        return output.toByteArray();
    }

    private static final long duration = Long.getLong("bench.seconds", 60L) * 1_000_000_000L;
    private static final boolean travel = Boolean.getBoolean("bench.travel");
    private static final boolean menu = Boolean.getBoolean("bench.menu");
    private static boolean selectWorld = Boolean.getBoolean("bench.fromTitle");
    private static final long[] elapsed = new long[100_000], work = new long[elapsed.length];
    private static final long[] ticks = new long[8192], tickTimes = new long[ticks.length];
    private static volatile int tickCount;
    private static volatile long start;
    private static int frames;
    private static long firstMs, clearMs, readyMs, response, pauseStart, pause, resume;
    private static boolean previous, finished, ascending;
    private static double x, z, distance;

    public static void tick(long nanos) {
        long origin = start;
        if (origin == 0) return;
        int n = tickCount;
        if (n >= ticks.length) return;
        tickTimes[n] = System.nanoTime() - origin;
        ticks[n] = nanos;
        tickCount = n + 1;
    }

    // Keep game types out of the agent's verifier until it registers the transformer.
    public static final class Client {
        public static void presented(Object client) {
            if (finished) return;
            Minecraft mc = (Minecraft) client;
            if (firstMs == 0) firstMs = System.currentTimeMillis();
            if (clearMs == 0 && mc.isGameLoadFinished() && mc.gui.overlay() == null)
                clearMs = System.currentTimeMillis();
            if (menu) {
                if (clearMs != 0 && mc.gui.overlay() == null) options(mc);
                return;
            }
            if (selectWorld) {
                if (clearMs != 0 && mc.gui.overlay() == null) openWorld(mc);
                return;
            }
            boolean active = mc.level != null && mc.player != null && mc.getSingleplayerServer() != null
                && mc.gui.screen() == null && mc.gui.overlay() == null && mc.isGameLoadFinished() && !mc.isPaused();
            if (pauseStart != 0) {
                if (pause == 0 && mc.isPaused() && mc.gui.screen() instanceof net.minecraft.client.gui.screens.PauseScreen) {
                    pause = System.nanoTime() - pauseStart;
                    mc.gui.screen().onClose();
                } else if (pause != 0 && active) {
                    resume = System.nanoTime() - pauseStart - pause;
                    stop(mc, true);
                } else if (System.nanoTime() - pauseStart > 10_000_000_000L) stop(mc, false);
                return;
            }
            if (start == 0) {
                boolean ready = previous && active;
                previous = active;
                if (!ready) return;
                readyMs = System.currentTimeMillis();
                x = mc.player.getX();
                z = mc.player.getZ();
                start = System.nanoTime();
                if (travel) {
                    // A disposable creative fixture, flying above terrain to keep the route repeatable.
                    var abilities = mc.player.getAbilities();
                    if (!abilities.mayfly) {
                        stop(mc, false);
                        return;
                    }
                    abilities.flying = true;
                    mc.player.onUpdateAbilities();
                    mc.options.keyJump.setDown(true);
                    ascending = true;
                    mc.options.keyUp.setDown(true);
                }
            }
            if (!active || frames == elapsed.length || mc.getFramerateLimitTracker().getFramerateLimit() != 260) {
                stop(mc, false);
                return;
            }
            long time = System.nanoTime() - start;
            elapsed[frames] = time;
            work[frames++] = mc.getFrameTimeNs();
            distance = Math.hypot(mc.player.getX() - x, mc.player.getZ() - z);
            if (travel && response == 0 && distance > .01) response = time;
            if (ascending && time >= 2_000_000_000L) {
                mc.options.keyJump.setDown(false);
                ascending = false;
            }
            if (time >= duration) {
                start = 0;
                if (travel) mc.options.keyUp.setDown(false);
                pauseStart = System.nanoTime();
                mc.pauseGame(false);
            }
        }

        // Dispatch at the title screen boundary, then wait for the next screen to be presented.
        private static void options(Minecraft mc) {
            if (readyMs != 0) {
                if (mc.gui.screen() instanceof OptionsScreen) {
                    response = System.currentTimeMillis();
                    stop(mc, true);
                }
                return;
            }
            if (mc.gui.screen() instanceof TitleScreen title) readyMs = click(title, "menu.options");
        }

        private static void openWorld(Minecraft mc) {
            if (mc.gui.screen() instanceof TitleScreen title) click(title, "menu.singleplayer");
            if (!(mc.gui.screen() instanceof SelectWorldScreen picker)) return;
            for (var child : picker.children()) {
                if (!(child instanceof WorldSelectionList list) || list.children().size() != 1) continue;
                if (list.children().getFirst() instanceof WorldSelectionList.WorldListEntry world && world.canInteract()) {
                    selectWorld = false;
                    list.setSelected(world);
                    world.joinWorld();
                    return;
                }
            }
        }

        private static long click(TitleScreen title, String key) {
            String label = Component.translatable(key).getString();
            for (var child : title.children()) {
                if (!(child instanceof Button button) || !button.isActive()
                        || !button.getMessage().getString().equals(label)) continue;
                var click = new MouseButtonEvent(button.getX() + button.getWidth() / 2.0,
                    button.getY() + button.getHeight() / 2.0, new MouseButtonInfo(InputConstants.MOUSE_BUTTON_LEFT, 0));
                long sent = System.currentTimeMillis();
                return title.mouseClicked(click, false) ? sent : 0;
            }
            return 0;
        }

        private static void stop(Minecraft mc, boolean complete) {
            finished = true;
            start = 0;
            int count = tickCount;
            if (travel) mc.options.keyUp.setDown(false);
            // Schedule the save and stop outside renderFrame, including evidence failures.
            Thread.startVirtualThread(() -> mc.execute(() -> {
                try {
                    if (mc.level != null) mc.disconnectWithSavingScreen();
                    if (!complete) return;
                    try (var file = Files.newBufferedWriter(Path.of("gameplay.tsv"))) {
                        file.write(firstMs + "\t" + clearMs + "\t" + readyMs + "\t" + response + "\t"
                            + distance + "\t" + pause + "\t" + resume + "\n");
                        for (int i = 0; i < frames; i++) file.write("frame\t" + elapsed[i] + "\t" + work[i] + "\n");
                        for (int i = 0; i < count; i++) file.write("tick\t" + tickTimes[i] + "\t" + ticks[i] + "\n");
                    }
                } catch (IOException e) {
                    throw new UncheckedIOException(e);
                } finally {
                    mc.stop();
                }
            }));
        }
    }
}
