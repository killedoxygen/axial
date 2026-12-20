package axial;

import java.lang.invoke.CallSite;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.lang.invoke.MutableCallSite;

/** Game-facing API. No mapped names, game instances or class loaders escape a callback. */
public final class Minecraft {
    public enum Milestone { LOADING, TITLE, WORLD }

    public interface Canvas {
        void fill(int left, int top, int right, int bottom, int color) throws Throwable;
        void text(String label, int x, int y, int color) throws Throwable;
    }

    /** Immutable observation, measured from runtime entry. Zero means not observed. */
    public static final class Timings {
        public final long registryNanos, firstDrawNanos, firstWorldNanos;
        public final int checksSkipped;

        private Timings(long registry, long draw, long world, int skipped) {
            registryNanos = registry;
            firstDrawNanos = draw;
            firstWorldNanos = world;
            checksSkipped = skipped;
        }
    }

    static volatile Minecraft client;
    final Target target;
    public final String version, java;
    // Capture the process output before Minecraft redirects its logger.
    private final java.io.PrintStream output = System.out;
    private final long start;
    private volatile long firstDraw, firstWorld;
    private Gameplay gameplay;
    private MutableCallSite frames;

    Minecraft(Target target, long start) {
        this.target = target;
        this.start = start;
        version = target.version;
        java = target.java;
        if (target.gameplay != null) gameplay = new Gameplay(target.gameplay);
    }

    public static Minecraft current() {
        return client;
    }

    public Timings timings() {
        long draw = firstDraw;
        long registry = Support.elapsed;
        return new Timings(registry, draw, firstWorld, registry == 0 ? 0 : Support.hits);
    }

    public Milestone milestone() {
        if (firstWorld != 0) return Milestone.WORLD;
        return firstDraw == 0 ? Milestone.LOADING : Milestone.TITLE;
    }

    // Once the world is visible, the VM can eliminate the entire frame callback.
    public static CallSite linkFrame(MethodHandles.Lookup caller, String name, MethodType type)
            throws ReflectiveOperationException {
        Minecraft game = current();
        game.frames = new MutableCallSite(MethodHandles.lookup()
            .findVirtual(Minecraft.class, "frame", type).bindTo(game));
        return game.frames;
    }

    private void frame(Object client) {
        try {
            gameplay.frame(client, this);
        } catch (ReflectiveOperationException | RuntimeException | LinkageError unavailable) {
            finishSampling();
        }
    }

    public static void tick(boolean start) {
        Minecraft game = current();
        if (game != null && game.gameplay != null) game.gameplay.tick(start, game);
    }

    void enteredWorld(long now) {
        if (firstWorld != 0) return;
        firstWorld = now - start;
        Preparation.finish();
        output.println("Axial/1 world " + firstWorld / 1000000);
    }

    void sampled(String kind, long nanos) {
        output.println("Axial/1 " + kind + " " + Math.max(1L, nanos / 1000));
    }

    void finishSampling() {
        gameplay = null;
        frames.setTarget(MethodHandles.identity(Object.class).asType(frames.type()));
        MutableCallSite.syncAll(new MutableCallSite[]{frames});
    }

    // Only the render thread publishes a draw. Reopening menus cannot reset it.
    void drewMenu() {
        if (firstDraw != 0) return;
        firstDraw = System.nanoTime() - start;
        Preparation.finish();
        Timings timing = timings();
        output.println("Axial/1 title " + timing.firstDrawNanos / 1000000 + " "
            + timing.registryNanos / 1000000 + " " + timing.checksSkipped);
    }
}
