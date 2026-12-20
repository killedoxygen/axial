package axial;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.Arrays;

/** All game reads and sampler state belong to the client thread. */
final class Gameplay {
    static final boolean DIAGNOSTICS = "1".equals(System.getenv("AXIAL_GAMEPLAY_DIAGNOSTICS"));

    static final class Binding {
        final String frame, tick, level, player, screen, overlay, loaded;

        Binding(String[] names) {
            frame = names[1];
            tick = names[2];
            level = names[3];
            player = names[4];
            screen = names[5];
            overlay = names[6];
            loaded = names[7];
        }
    }

    static final class View {
        private final Field level, player, screen;
        private final Method current, overlay, loaded;

        View(Class<?> client, Binding names) throws ReflectiveOperationException {
            level = client.getField(names.level);
            player = client.getField(names.player);
            screen = client.getField(names.screen);
            Class<?> ui = names.screen.equals("gui") ? screen.getType() : client;
            current = ui == client ? null : ui.getMethod("screen");
            overlay = ui.getMethod(names.overlay);
            loaded = names.loaded.equals("-") ? null : client.getMethod(names.loaded);
        }

        boolean playable(Object client) throws ReflectiveOperationException {
            if (level.get(client) == null || player.get(client) == null) return false;
            Object display = screen.get(client);
            Object ui = current == null ? client : display;
            return ui != null && (current == null ? display : current.invoke(ui)) == null
                && overlay.invoke(ui) == null && (loaded == null || Boolean.TRUE.equals(loaded.invoke(client)));
        }
    }

    private final Binding binding;
    private View view;
    private boolean previous, sampling;
    private final long[] frames = DIAGNOSTICS ? new long[200] : null;
    private final long[] ticks = DIAGNOSTICS ? new long[100] : null;
    private int frameCount, tickCount;
    private long lastFrame, tickStart;

    Gameplay(Binding binding) {
        this.binding = binding;
    }

    void frame(Object client, Minecraft game) throws ReflectiveOperationException {
        if (view == null) view = new View(client.getClass(), binding);
        boolean playable = view.playable(client);
        sampling = previous && playable;
        previous = playable;
        if (!sampling) {
            lastFrame = 0;
            return;
        }
        long now = System.nanoTime();
        game.enteredWorld(now);
        if (!DIAGNOSTICS) {
            game.finishSampling();
            return;
        }
        if (lastFrame != 0 && frameCount < frames.length) {
            frames[frameCount++] = now - lastFrame;
            if (frameCount == frames.length) game.sampled("frame", percentile(frames));
        }
        lastFrame = now;
        if (frameCount == frames.length && tickCount == ticks.length) game.finishSampling();
    }

    void tick(boolean start, Minecraft game) {
        if (!sampling || tickCount == ticks.length) return;
        if (start) tickStart = System.nanoTime();
        else if (tickStart != 0) {
            ticks[tickCount++] = System.nanoTime() - tickStart;
            tickStart = 0;
            if (tickCount == ticks.length) game.sampled("tick", percentile(ticks));
        }
    }

    private static long percentile(long[] samples) {
        Arrays.sort(samples);
        return samples[samples.length * 95 / 100 - 1];
    }
}
