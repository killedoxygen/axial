package bench;

import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.function.Function;

/** In-process test driver. Game classes remain untouched, including in the packaging trials. */
public final class Play {
    private static final Properties names = new Properties();
    private static final boolean modern = Boolean.getBoolean("bench.modern");
    private static final String mode = System.getProperty("bench.mode");
    private static final long duration = Long.getLong("bench.seconds") * 1_000_000_000L;
    private static final long deadline = System.nanoTime() + duration + 80_000_000_000L;
    private static final StringBuilder trace = new StringBuilder();
    private static ClassLoader loader;
    private static Object client;

    public static void main(String[] args) throws Exception {
        try (var file = Files.newBufferedReader(Path.of("names.properties"))) {
            names.load(file);
        }
        Thread owner = Thread.currentThread();
        Thread.ofPlatform().daemon().name("Workload").start(() -> {
            try {
                // Wait for normal initialization. Loading Minecraft earlier can change the loader's behavior.
                while (owner.isAlive()) {
                    for (var frame : owner.getStackTrace()) {
                        if (frame.getClassName().equals(names.get("Minecraft"))
                                && frame.getMethodName().equals(name("Minecraft.run"))) {
                            loader = owner.getContextClassLoader();
                            client = call(null, "Minecraft.getInstance");
                            run();
                            return;
                        }
                    }
                    Thread.sleep(10);
                }
            } catch (Throwable failure) {
                try (var out = new PrintWriter("failure.txt")) { failure.printStackTrace(out); }
                catch (IOException ignored) {}
            } finally {
                if (client != null) ((Executor) client).execute(() -> {
                    try {
                        if (modern && get(client, "Minecraft.player") != null) call(client, "Minecraft.disconnectWithSavingScreen");
                    } catch (Exception e) {
                        e.printStackTrace();
                    } finally {
                        try { call(client, "Minecraft.stop"); } catch (Exception e) { e.printStackTrace(); }
                    }
                });
            }
        });
        Class.forName(System.getProperty("bench.main")).getMethod("main", String[].class).invoke(null, (Object) args);
    }

    private static String name(String key) {
        return names.getProperty(key, key.substring(key.indexOf('.') + 1));
    }

    private static Class<?> type(String key) throws Exception {
        return Class.forName(names.getProperty(key, key), false, loader);
    }

    private static Class<?> owner(String key) throws Exception {
        return type(key.substring(0, key.indexOf('.')));
    }

    private static Object get(Object target, String key) throws Exception {
        var field = owner(key).getDeclaredField(name(key));
        field.setAccessible(true);
        return field.get(target);
    }

    private static Object call(Object target, String key, Object... args) throws Exception {
        Class<?>[] params = new Class<?>[args.length];
        for (int i = 0; i < args.length; i++) params[i] = switch (args[i]) {
            case Boolean value -> boolean.class;
            case Float value -> float.class;
            case Integer value -> int.class;
            case Double value -> double.class;
            default -> args[i].getClass();
        };
        return owner(key).getMethod(name(key), params).invoke(target, args);
    }

    private static <T> T on(Object thread, Callable<T> task) throws Exception {
        var result = new FutureTask<>(task);
        ((Executor) thread).execute(result);
        return result.get(45, TimeUnit.SECONDS);
    }

    private static void event(String label) {
        trace.append(label).append('\t').append(System.currentTimeMillis()).append('\n');
    }

    private static Object screen() throws Exception {
        return modern ? call(get(client, "Minecraft.gui"), "Gui.screen") : get(client, "Minecraft.screen");
    }

    private static boolean clear() throws Exception {
        return (boolean) call(client, "Minecraft.isGameLoadFinished")
            && (modern ? call(get(client, "Minecraft.gui"), "Gui.overlay") : call(client, "Minecraft.getOverlay")) == null;
    }

    private static boolean active() throws Exception {
        return clear() && screen() == null && get(client, "Minecraft.player") != null
            && call(client, "Minecraft.getSingleplayerServer") != null && !(boolean) call(client, "Minecraft.isPaused");
    }

    private static void until(Callable<Boolean> action) throws Exception {
        while (!on(client, action)) {
            if (System.nanoTime() > deadline) throw new IOException("Timeout at " + on(client, Play::screen));
            Thread.sleep(6);
        }
    }

    // A completed future on first observation gives an upper bound only.
    private static CompletableFuture<Long> reload;
    private static boolean observedLate;

    private static boolean title() throws Exception {
        if (reload == null) {
            Object overlay = modern ? call(get(client, "Minecraft.gui"), "Gui.overlay") : call(client, "Minecraft.getOverlay");
            if (type("LoadingOverlay").isInstance(overlay)) {
                Object instance = get(overlay, "LoadingOverlay.reload");
                var done = (CompletableFuture<?>) call(instance, "ReloadInstance.done");
                observedLate = done.isDone();
                reload = done.thenApply(ignored -> System.currentTimeMillis());
            }
        }
        return clear() && type("TitleScreen").isInstance(screen());
    }

    private static void run() throws Exception {
        event("loop");
        if (mode.equals("menu") || mode.equals("create")) {
            until(Play::title);
            event("title");
            if (reload != null && reload.isDone() && !reload.isCompletedExceptionally()) {
                trace.append("reload_done\t").append(reload.join()).append('\n');
                trace.append("reload_late\t").append(observedLate ? 1 : 0).append('\n');
            }
            if (mode.equals("menu")) {
                until(() -> {
                    if (!clickOptions()) return false;
                    event("click_handled");
                    return true;
                });
                until(() -> clear() && type("OptionsScreen").isInstance(screen()));
                event("options");
                save();
                return;
            }
            on(client, () -> { create(); return null; });
        }
        until(Play::active);
        until(Play::active);
        event("world");
        play();
        on(client, () -> call(client, "Minecraft.pauseGame", false));
        until(() -> type("PauseScreen").isInstance(screen()) && (boolean) call(client, "Minecraft.isPaused"));
        event("pause");
        on(client, () -> call(screen(), "Screen.onClose"));
        until(Play::active);
        event("resume");
        save();
    }

    private static void save() throws IOException {
        event("quit");
        Files.writeString(Path.of("trace.tsv"), trace);
    }

    private static boolean clickOptions() throws Exception {
        Object title = screen();
        String label = (String) call(null, "I18n.get", "menu.options", new Object[0]);
        for (Object widget : (List<?>) call(title, "ContainerEventHandler.children")) {
            if (!type("Button").isInstance(widget) || !(boolean) call(widget, "NarratableEntry.isActive")) continue;
            Object text = call(widget, "AbstractWidget.getMessage");
            if (!label.equals(text.getClass().getMethod("getString").invoke(text))) continue;
            double x = (int) call(widget, "LayoutElement.getX") + (int) call(widget, "LayoutElement.getWidth") / 2.0;
            double y = (int) call(widget, "LayoutElement.getY") + (int) call(widget, "LayoutElement.getHeight") / 2.0;
            event("click");
            if (!modern) return (boolean) call(title, "GuiEventListener.mouseClicked", x, y, 0);
            call(client, "Minecraft.setLastInputType", type("net.minecraft.client.InputType").getField("MOUSE").get(null));
            var button = type("net.minecraft.client.input.MouseButtonInfo");
            var click = type("net.minecraft.client.input.MouseButtonEvent").getConstructor(double.class, double.class, button)
                .newInstance(x, y, button.getConstructor(int.class, int.class).newInstance(1, 0));
            return (boolean) call(title, "GuiEventListener.mouseClicked", click, false);
        }
        return false;
    }

    private static void create() throws Exception {
        var level = type("LevelSettings");
        var mode = type("GameType");
        var config = type("WorldDataConfiguration");
        var survival = get(null, "GameType.SURVIVAL");
        var normal = get(null, "Difficulty.NORMAL");
        var vanilla = get(null, "WorldDataConfiguration.DEFAULT");
        Object settings;
        if (modern) {
            var diff = type("net.minecraft.world.level.LevelSettings$DifficultySettings");
            settings = level.getConstructor(String.class, mode, diff, boolean.class, config).newInstance("bench",
                survival, diff.getConstructor(type("Difficulty"), boolean.class, boolean.class).newInstance(normal, false, false),
                false, vanilla);
        } else {
            var rules = type("GameRules");
            settings = level.getConstructor(String.class, mode, boolean.class, type("Difficulty"), boolean.class, rules, config)
                .newInstance("bench", survival, false, normal, false, rules.getConstructor().newInstance(), vanilla);
        }
        var options = type("WorldOptions").getConstructor(long.class, boolean.class, boolean.class)
            .newInstance(Long.getLong("bench.seed"), true, false);
        var dimensions = type("WorldPresets").getMethod(name("WorldPresets.createNormalWorldDimensions"),
            type(modern ? "net.minecraft.core.HolderLookup$Provider" : "RegistryAccess"));
        Function<Object,Object> generator = registry -> {
            try { return dimensions.invoke(null, registry); }
            catch (Exception e) { throw new IllegalStateException(e); }
        };
        Object flow = call(client, "Minecraft.createWorldOpenFlows");
        type("WorldOpenFlows").getMethod(name("WorldOpenFlows.createFreshLevel"), String.class, level,
            type("WorldOptions"), Function.class, type("Screen")).invoke(flow, "bench", settings, options, generator, screen());
    }

    // Read each ring on its owning thread. Validate frame coverage against the game's
    // monotonic clock so a wrapped or reset buffer cannot silently hide a stall.
    private static long firstFrame, lastFrame;
    private static int nextTick;
    private static double x, z, distance;
    private static int minX, maxX, minZ, maxZ;

    private static long frames() throws Exception {
        long end = (long) get(client, "Minecraft.lastNanoTime");
        if (lastFrame == 0) {
            // The game has its own clock. Place its first frame on the wall clock used by the GC log.
            long age = (long) call(null, "Util.getNanos") - end;
            long nanos = System.nanoTime(), wall = System.currentTimeMillis();
            firstFrame = lastFrame = end;
            trace.append("first_frame_ms\t").append(wall - Math.round(age / 1e6)).append('\n');
            trace.append("first_frame_nanos\t").append(nanos - age).append('\n');
        }
        Object log = get(call(client, "Minecraft.getDebugOverlay"), "DebugScreenOverlay.frameTimeLogger");
        long[][] samples = (long[][]) get(log, "LocalSampleLogger.samples");
        int start = (int) get(log, "LocalSampleLogger.start");
        int size = (int) get(log, "LocalSampleLogger.size");
        int i = size;
        long cursor = end;
        while (i > 0 && cursor > lastFrame) cursor -= samples[(start + --i) % samples.length][0];
        if (cursor != lastFrame) throw new IOException("Incomplete frame history");
        for (; i < size; i++) {
            long gap = samples[(start + i) % samples.length][0];
            cursor += gap;
            trace.append("frame\t").append(cursor - firstFrame).append('\t').append(gap).append('\n');
        }
        lastFrame = end;
        return end - firstFrame;
    }

    private static void ticks(Object server) throws Exception {
        int count = (int) call(server, "MinecraftServer.getTickCount");
        long[] ring = (long[]) call(server, "MinecraftServer.getTickTimesNanos");
        if (nextTick == 0) {
            // A slow overlay delays this first count. Recover the join burst from the ring.
            trace.append("first_count\t").append(count).append('\n');
            nextTick = Math.max(1, count - ring.length + 2);
        }
        if (count - nextTick >= ring.length - 1) throw new IOException("Incomplete tick history");
        while (nextTick < count) {
            trace.append("tick\t").append(nextTick).append('\t').append(ring[nextTick % ring.length]).append('\n');
            nextTick++;
        }
    }

    // Seed 42. Follow the inlet, cross the beach and turn downriver. Steer
    // using the observed position so minor tick differences do not accumulate.
    private static final double[][] route = {
        {-26, -4}, {-24, 1}, {-16, 4.5}, {-11, 4.5}, {-4, 4.5}, {5, 9}, {18, 19},
        {45, 23}, {44, 44}, {42, 68}, {30, 94}, {52, 127}, {68, 182}
    };
    private static int waypoint;

    private static float heading(double seconds) {
        while (waypoint + 1 < route.length && Math.hypot(route[waypoint][0] - x, route[waypoint][1] - z) < (waypoint == 4 ? 0.9 : 2)) waypoint++;
        double yaw = Math.toDegrees(Math.atan2(x - route[waypoint][0], route[waypoint][1] - z));
        return (float) (yaw + (waypoint == 4 ? 1 : 12) * Math.sin(seconds * 1.7));
    }

    private static void play() throws Exception {
        var server = on(client, () -> call(client, "Minecraft.getSingleplayerServer"));
        var player = on(client, () -> get(client, "Minecraft.player"));
        var options = on(client, () -> get(client, "Minecraft.options"));
        var forward = get(options, "Options.keyUp");
        var jump = get(options, "Options.keyJump");
        long elapsed = 0, nextRead = 0;
        while (elapsed < duration) {
            elapsed = on(client, () -> {
                if (!active() || player != get(client, "Minecraft.player")) throw new IOException("Lost control");
                long t = frames();
                double px = (double) call(player, "Entity.getX");
                double pz = (double) call(player, "Entity.getZ");
                int cx = (int) Math.floor(px / 16), cz = (int) Math.floor(pz / 16);
                if (t == 0) {
                    x = px; z = pz;
                    minX = maxX = cx; minZ = maxZ = cz;
                }
                minX = Math.min(minX, cx); maxX = Math.max(maxX, cx);
                minZ = Math.min(minZ, cz); maxZ = Math.max(maxZ, cz);
                distance += Math.hypot(px - x, pz - z);
                x = px; z = pz;
                if (mode.equals("world")) {
                    trace.append("position\t").append(t).append('\t').append(px).append('\t').append(pz).append('\n');
                    double seconds = t / 1e9;
                    if (t == 0 && modern) waypoint = 1;
                    call(player, "Entity.setYRot", heading(seconds));
                    call(forward, "KeyMapping.setDown", t < duration);
                    call(jump, "KeyMapping.setDown", t < duration);
                }
                return t;
            });
            if (elapsed >= nextRead || elapsed >= duration) {
                on(server, () -> { ticks(server); return null; });
                nextRead = elapsed + 700_000_000L;
            }
            if (elapsed < duration) Thread.sleep(90);
        }
        trace.append("waypoint\t").append(waypoint).append('\n');
        trace.append("blocks\t").append(Math.round(distance)).append('\n');
        trace.append("span\t").append(Math.max(maxX - minX, maxZ - minZ)).append('\n');
    }
}
