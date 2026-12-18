package axial;

import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.ref.WeakReference;
import java.lang.reflect.Method;
import java.util.Locale;

/** Uses the game's font and drawing context. The badge never captures input. */
public final class Menu {
    private static Menu panel;
    private static boolean disabled;
    private static WeakReference<Object> firstOverlay, firstTitle;

    private final String time;
    private final String registry;
    private final String hits;
    private final int segment;
    private final int width;
    private final MethodHandle fill, text;

    private Menu(long duration, ClassLoader loader) throws ReflectiveOperationException {
        Target.Screen screen = Bridge.game.screen;
        Class<?> owner = Class.forName(screen.owner.replace('/', '.'), false, loader);
        Class<?> font = Class.forName(screen.font.replace('/', '.'), false, loader);
        Class<?> pose = screen.pose ? Class.forName(screen.graphics.replace('/', '.'), false, loader) : null;

        // Normalize the four drawing APIs once, without retaining screens or graphics contexts.
        Method rectangle = pose == null
            ? owner.getDeclaredMethod(screen.fill, int.class, int.class, int.class, int.class, int.class)
            : owner.getDeclaredMethod(screen.fill, pose, int.class, int.class, int.class, int.class, int.class);
        rectangle.setAccessible(true);
        MethodHandles.Lookup lookup = MethodHandles.lookup();
        MethodHandle box = lookup.unreflect(rectangle);
        fill = box.type().parameterCount() == 5 ? MethodHandles.dropArguments(box, 0, Object.class) : box;

        MethodHandle label;
        if (screen.classic) {
            label = lookup.unreflect(owner.getDeclaredMethod(screen.text,
                font, String.class, int.class, int.class, int.class));
        } else if (screen.pose) {
            label = lookup.unreflect(owner.getDeclaredMethod(screen.text,
                pose, font, String.class, int.class, int.class, int.class));
        } else {
            label = lookup.unreflect(owner.getDeclaredMethod(screen.text,
                font, String.class, int.class, int.class, int.class, boolean.class));
            label = MethodHandles.insertArguments(label, 6, false);
        }
        text = label.type().parameterCount() == 6 ? MethodHandles.dropArguments(label, 0, Object.class) : label;
        time = seconds(duration);
        width = 87 + 6 * Math.max(0, time.length() - 5);
        registry = Support.elapsed == 0 ? null : seconds(Support.elapsed);
        hits = String.format(Locale.ROOT, "%,d", Support.hits);
        segment = (int) Math.min(136, 136L * Support.elapsed / Math.max(1, duration));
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

    public static void draw(Object screen, Object gui, Object font, int x, int y, boolean visible) {
        if (!visible || disabled) return;
        try {
            if (panel == null) panel = new Menu(System.nanoTime() - Bridge.start, screen.getClass().getClassLoader());
            panel.render(screen, gui, font, x >= 5 && x < 5 + panel.width && y >= 5 && y < 24);
        } catch (Throwable failure) {
            if (failure instanceof Error && !(failure instanceof LinkageError)) throw (Error) failure;
            disabled = true;
        }
    }

    private void render(Object screen, Object gui, Object font, boolean hover) throws Throwable {
        int mint = 0xff70f4ca, white = 0xfff3f6ff, muted = 0xffb7c1d9;
        int right = hover ? 157 : 5 + width;
        int bottom = hover ? 78 : 24;
        fill.invoke(gui, 6, 5, right - 1, bottom, 0xf2111728);
        fill.invoke(gui, 5, 6, 6, bottom - 1, 0xf2111728);
        fill.invoke(gui, right - 1, 6, right, bottom - 1, 0xf2111728);
        // Pixel peaks and a split bar for registry time and the rest of startup.
        fill.invoke(gui, 11, 16, 13, 19, mint);
        fill.invoke(gui, 13, 13, 15, 17, mint);
        fill.invoke(gui, 15, 10, 17, 14, mint);
        fill.invoke(gui, 17, 13, 19, 17, mint);
        fill.invoke(gui, 19, 16, 21, 19, mint);
        fill.invoke(gui, 15, 17, 17, 19, 0xff939eff);
        text.invoke(screen, gui, font, "Axial", 26, 11, white);
        text.invoke(screen, gui, font, hover ? "Startup" : time, 55, 11, mint);
        if (!hover) return;
        fill.invoke(gui, 13, 27, 149, 30, 0xff939eff);
        if (segment > 0) fill.invoke(gui, 13, 27, 13 + segment, 30, mint);
        text.invoke(screen, gui, font, registry == null ? "Minecraft" : "Registry", 13, 36, muted);
        text.invoke(screen, gui, font, registry == null ? Bridge.game.version : registry, 103, 36, mint);
        text.invoke(screen, gui, font, "First draw", 13, 49, muted);
        text.invoke(screen, gui, font, time, 103, 49, white);
        boolean cached = Support.hits > 0;
        text.invoke(screen, gui, font, cached ? "Checks skipped" : "Java", 13, 62, muted);
        text.invoke(screen, gui, font, cached ? hits : Bridge.game.java, 103, 62, white);
    }
}
