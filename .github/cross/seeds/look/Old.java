package look;

import java.io.File;
import java.lang.reflect.*;
import java.util.*;
import java.util.concurrent.*;

/** A look at the versions before 1.13, where Forge calls members by their numbers. */
final class Old {
    private static ClassLoader loader;
    private Object game;

    private static Class<?> c(String name) throws Exception { return Class.forName(name, false, loader); }

    private static Field field(Object on, String name) throws Exception {
        for (Class<?> type = on.getClass(); type != null; type = type.getSuperclass()) try { Field f = type.getDeclaredField(name); f.setAccessible(true); return f; } catch (NoSuchFieldException next) { /* above */ }
        throw new NoSuchFieldException(name + " of " + on.getClass());
    }
    private static Object get(Object on, String name) throws Exception { return field(on, name).get(on); }

    private static Object call(Object on, String name, Object... args) throws Exception { return inside(on.getClass(), on, name, args); }
    private static Object inside(Class<?> owner, Object on, String name, Object... args) throws Exception {
        for (Class<?> type = owner; type != null; type = type.getSuperclass()) for (Method m : type.getDeclaredMethods()) if (m.getName().equals(name) && m.getParameterCount() == args.length) {
            m.setAccessible(true);
            try { return m.invoke(on, args); } catch (InvocationTargetException failed) { throw failed.getCause() instanceof Exception ? (Exception) failed.getCause() : failed; }
        }
        throw new NoSuchMethodException(name + " of " + owner);
    }

    interface Work { Object run() throws Exception; }

    /** Runs in the thread of the game. */
    private Object on(Object where, Work work) throws Exception {
        CompletableFuture<Object> done = new CompletableFuture<>();
        call(where, "func_152344_a", (Runnable) () -> { try { done.complete(work.run()); } catch (Throwable t) { done.completeExceptionally(t); } });
        return done.get(600, TimeUnit.SECONDS);
    }

    private void title() throws Exception {
        Method known = ClassLoader.class.getDeclaredMethod("findLoadedClass", String.class);
        known.setAccessible(true);
        while ((loader = (ClassLoader) Class.forName("net.minecraft.launchwrapper.Launch").getField("classLoader").get(null)) == null) Thread.sleep(50);
        Class<?> type;
        // Asking for the class would load it before the game does.
        while ((type = (Class<?>) known.invoke(loader, "net.minecraft.client.Minecraft")) == null) Thread.sleep(100);
        Thread.sleep(3000);
        while ((game = inside(type, null, "func_71410_x")) == null) Thread.sleep(100);
        long since = 0;
        while (true) {
            Object screen = get(game, "field_71462_r");
            if (screen != null && since == 0) since = System.nanoTime();
            if (screen != null && (screen.getClass().getName().contains("MainMenu") || System.nanoTime() - since > 40000000000L)) { Look.say("title " + screen.getClass().getName()); break; }
            Thread.sleep(50);
        }
        Thread.sleep(4000);
    }

    private Object player() throws Exception { return get(game, "field_71439_g"); }

    private void join(String name) throws Exception {
        Look.say("open " + name);
        call(game, "func_152344_a", (Runnable) () -> { try { call(game, "func_71371_a", name, name, null); } catch (Throwable t) { for (Throwable c = t; c != null; c = c.getCause()) for (int i = 0; i < Math.min(8, c.getStackTrace().length); i++) Look.say("trace " + (i == 0 ? c + " " : "") + c.getStackTrace()[i]); Look.say("open failed " + t); } });
        String last = "";
        while (player() == null || get(game, "field_71462_r") != null) {
            Object screen = get(game, "field_71462_r");
            if (screen != null && !screen.getClass().getName().equals(last)) Look.say("screen " + (last = screen.getClass().getName()));
            Thread.sleep(20);
        }
        Look.say("playing");
        Thread.sleep(5000);
    }

    private final double[] spot = new double[5];

    private void stand() throws Exception {
        on(game, () -> {
            Object player = player(), can = get(player, "field_71075_bZ");
            field(can, "field_75101_c").setBoolean(can, true);
            field(can, "field_75100_b").setBoolean(can, true);
            call(player, "func_70080_a", spot[0], spot[1], spot[2], (float) spot[3], (float) spot[4]);
            for (String speed : new String[]{"field_70159_w", "field_70181_x", "field_70179_y"}) field(player, speed).setDouble(player, 0);
            field(get(game, "field_71474_y"), "field_74319_N").setBoolean(get(game, "field_71474_y"), true);
            return null;
        });
    }

    private void at(String[] s) throws Exception {
        for (int i = 0; i < 5; i++) spot[i] = Double.parseDouble(s[i + 1]);
        // Land that has to be made first takes its time.
        for (int i = 0; i < 40; i++) { stand(); Thread.sleep(500); }
    }

    private void picture(String name) throws Exception {
        for (int copy = 0; copy < 2; copy++) {
            stand();
            Thread.sleep(1500);
            String file = new File(Look.out).getName() + "." + name + "." + copy + ".png";
            File folder = new File("look-pictures");
            // The game makes only the last folder itself.
            folder.mkdirs();
            Object told = on(game, () -> inside(c("net.minecraft.util.ScreenShotHelper"), null, "func_148259_a", folder, file, get(game, "field_71443_c"), get(game, "field_71440_d"), call(game, "func_147110_a")));
            File made = new File(folder, "screenshots/" + file);
            for (int i = 0; i < 100 && made.length() == 0; i++) Thread.sleep(100);
            if (made.length() == 0) Look.say("no picture " + told + " " + (told == null ? "" : call(told, "func_150260_c")));
            Thread.sleep(1500);
            java.nio.file.Files.move(made.toPath(), new File(Look.out + "." + name + "." + copy + ".png").toPath(), java.nio.file.StandardCopyOption.REPLACE_EXISTING);
            Look.say("picture " + name + " " + copy + " " + get(game, "field_71443_c") + "x" + get(game, "field_71440_d"));
        }
    }

    private void commands(String file) throws Exception {
        Object server = call(game, "func_71401_C"), commands = call(server, "func_71187_D");
        int failed = 0;
        for (String line : java.nio.file.Files.readAllLines(new File(file).toPath())) {
            Work work = () -> call(commands, "func_71556_a", server, line);
            try { Object n; try { n = on(server, work); } catch (NoSuchMethodException older) { n = work.run(); Thread.sleep(20); } if (n instanceof Integer && (int) n == 0) failed++; }
            catch (Exception e) { failed++; Look.say("command broke " + line + " " + e); }
        }
        Look.say("commands " + failed + " failed");
    }

    void run() throws Exception {
        title();
        for (String step : Look.plan.getProperty("steps").split(";")) {
            String[] s = step.trim().split(" ");
            Look.say("step " + step.trim());
            switch (s[0]) {
                case "join": join(s[1]); break;
                case "at": at(s); break;
                case "file": commands(s[1]); break;
                case "picture": picture(s[1]); break;
                case "sleep": Thread.sleep((long) (1000 * Double.parseDouble(s[1]))); break;
                case "reload": on(game, () -> { call(game, "func_110436_a"); return null; }); Thread.sleep(8000); break;
                case "language":
                    on(game, () -> {
                        Object manager = call(game, "func_135016_M");
                        for (Object language : (Iterable<?>) call(manager, "func_135040_d")) if (((String) call(language, "func_135034_a")).equalsIgnoreCase(s[1])) {
                            call(manager, "func_135045_a", language);
                            Object options = get(game, "field_71474_y");
                            field(options, "field_74363_ab").set(options, call(language, "func_135034_a"));
                            Look.say("language " + call(language, "func_135034_a"));
                        }
                        call(game, "func_110436_a");
                        return null;
                    });
                    Thread.sleep(8000);
                    break;
                case "stop": on(game, () -> { call(game, "func_71400_g"); return null; }); Look.say("stopping"); Thread.sleep(120000); break;
                default: throw new Exception(step);
            }
        }
    }
}
