package axial;

import java.lang.ref.WeakReference;
import java.util.Locale;

/** Uses the game's font and drawing context. The badge never captures input. */
public final class Menu {
    private static Menu panel;
    private static Drawing drawing;
    private static boolean disabled;
    private static WeakReference<Object> firstOverlay, firstTitle;

    private final String time;
    private final boolean sawTitle;
    private final String registry;
    private final String hits;
    private final int segment;
    private final int width;
    private final Minecraft game;

    Menu(Minecraft game) {
        this.game = game;
        Minecraft.Timings timings = game.timings();
        long duration = timings.firstDrawNanos;
        sawTitle = duration != 0;
        time = sawTitle ? seconds(duration) : game.version;
        width = 87 + 6 * Math.max(0, time.length() - 5);
        registry = timings.registryNanos == 0 ? null : seconds(timings.registryNanos);
        hits = timings.checksSkipped == 0 ? null : String.format(Locale.ROOT, "%,d", timings.checksSkipped);
        segment = duration == 0 ? 0 : (int) Math.min(136, 136L * timings.registryNanos / duration);
    }

    private static String seconds(long nanos) {
        return String.format(Locale.ROOT, "%.2fs", nanos / 1e9);
    }

    public static float overlayDuration(Object overlay, boolean fadeIn) {
        if (firstOverlay == null) firstOverlay = new WeakReference<>(overlay);
        return !fadeIn && firstOverlay.get() == overlay ? 100f : 1000f;
    }

    public static float titleDuration(Object title, float duration) {
        if (firstTitle == null) firstTitle = new WeakReference<>(title);
        return firstTitle.get() == title ? duration / 10 : duration;
    }

    public static void draw(Object screen, Object gui, Object font, int x, int y, boolean visible, boolean title) {
        if (!visible || disabled) return;
        try {
            Minecraft game = Minecraft.current();
            if (drawing == null) drawing = Drawing.create(screen.getClass().getClassLoader());
            if (title && (panel == null || !panel.sawTitle)) {
                game.drewMenu();
                panel = null;
            }
            if (panel == null) panel = new Menu(game);
            drawing.draw(panel, screen, gui, font, x, y);
        } catch (Throwable failure) {
            if (failure instanceof Error && !(failure instanceof LinkageError)) throw (Error) failure;
            disabled = true;
        }
    }

    void render(Minecraft.Canvas canvas, int x, int y) throws Throwable {
        boolean hover = x >= 5 && x < 5 + width && y >= 5 && y < 24;
        int mint = 0xff70f4ca, white = 0xfff3f6ff, muted = 0xffb7c1d9;
        int right = hover ? 157 : 5 + width;
        int bottom = hover ? 78 : 24;
        canvas.fill(6, 5, right - 1, bottom, 0xf2111728);
        canvas.fill(5, 6, 6, bottom - 1, 0xf2111728);
        canvas.fill(right - 1, 6, right, bottom - 1, 0xf2111728);
        // Pixel peaks and a split bar for registry time and the rest of startup.
        canvas.fill(11, 16, 13, 19, mint);
        canvas.fill(13, 13, 15, 17, mint);
        canvas.fill(15, 10, 17, 14, mint);
        canvas.fill(17, 13, 19, 17, mint);
        canvas.fill(19, 16, 21, 19, mint);
        canvas.fill(15, 17, 17, 19, 0xff939eff);
        canvas.text("Axial", 26, 11, white);
        canvas.text(hover ? "Startup" : time, 55, 11, mint);
        if (!hover) return;
        canvas.fill(13, 27, 149, 30, 0xff939eff);
        if (segment > 0) canvas.fill(13, 27, 13 + segment, 30, mint);
        canvas.text(registry == null ? "Minecraft" : "Registry", 13, 36, muted);
        canvas.text(registry == null ? game.version : registry, 103, 36, mint);
        canvas.text(sawTitle ? "First draw" : "Version", 13, 49, muted);
        canvas.text(time, 103, 49, white);
        boolean cached = hits != null;
        canvas.text(cached ? "Checks skipped" : "Java", 13, 62, muted);
        canvas.text(cached ? hits : game.java, 103, 62, white);
    }
}
