package look;

import java.util.*;
import java.util.concurrent.*;
import java.util.function.*;

/** Opens worlds and gives commands. */
class World {
    Object game;

    interface Work<T> { T run() throws Exception; }

    /** Hands work to the thread of the game or of its server. The oldest ones have their own way for it. */
    static void hand(Object where, Runnable work) throws Exception {
        if (where instanceof Executor) ((Executor) where).execute(work);
        else G.call(where, G.is(where, "Minecraft") ? "Minecraft.execute" : "MinecraftServer.execute", work);
    }

    /** Runs in the thread of the game or of its server. */
    static <T> T on(Object where, Work<T> work) throws Exception {
        CompletableFuture<T> done = new CompletableFuture<>();
        hand(where, () -> {
            try { done.complete(work.run()); }
            catch (Throwable t) { done.completeExceptionally(t); }
        });
        return done.get(600, TimeUnit.SECONDS);
    }

    // Newer games keep both in another place.
    private Object place(String name) throws Exception { return G.has("Minecraft." + name) ? G.get(game, "Minecraft." + name) : G.get(G.get(game, "Minecraft.gui"), "Gui." + name); }
    Object screen() throws Exception { return place("screen"); }
    Object overlay() throws Exception { return G.has("Minecraft.launchIntegratedServer") ? null : place("overlay"); }
    void show(Object screen) throws Exception {
        if (G.has("Minecraft.setScreen")) G.call(game, "Minecraft.setScreen", screen);
        else G.call(G.get(game, "Minecraft.gui"), "Gui.setScreen", screen);
    }
    Object server() throws Exception { return G.get(game, "Minecraft.singleplayerServer"); }

    /** When the player could click for the first time. */
    int shown;

    void title() throws Exception {
        while ((game = G.get(null, "Minecraft.instance")) == null) Thread.sleep(20);
        // A mod may put another screen before the title. One that stays for three seconds counts from the moment it came.
        Object last = null;
        while (true) {
            Object now = overlay() != null ? null : screen();
            if (now != last) { last = now; shown = Look.ms(); }
            if (now != null && (G.is(now, "TitleScreen") || Look.ms() - shown > 3000)) break;
            Thread.sleep(20);
        }
        Look.say("title " + last.getClass().getName());
        Look.say("shown " + shown);
        int helpers = 0;
        for (Thread thread : Thread.getAllStackTraces().keySet()) if (thread.getName().startsWith("Worker-Main")) helpers++;
        Look.say("processors " + Runtime.getRuntime().availableProcessors() + " helpers " + helpers);
        // How much room Java leaves in its records of a method for guesses that failed. It names this option only once it is unlocked.
        String room;
        try { room = java.lang.management.ManagementFactory.getPlatformMXBean(com.sun.management.HotSpotDiagnosticMXBean.class).getVMOption("SpecTrapLimitExtraEntries").getValue(); }
        catch (RuntimeException locked) { room = "as Java has it, " + locked; }
        Look.say("room " + room);
        // Which face of a flat item comes first goes by the numbers that Java gave to the directions. The game asks in a table like this one.
        Object[] sides = G.c("Direction").getEnumConstants();
        Map<Object, Object> faces = new HashMap<>();
        faces.put(sides[3], 0);
        faces.put(sides[2], 0);
        Look.say("face " + (faces.keySet().iterator().next() == sides[2] ? "north" : "south"));
    }

    void reload() throws Exception {
        Look.say("reload");
        ((Future<?>) on(game, () -> G.call(game, "Minecraft.reloadResourcePacks"))).get(600, TimeUnit.SECONDS);
        while (overlay() != null) Thread.sleep(50);
        Look.say("reloaded");
        Thread.sleep(2000);
    }

    @SuppressWarnings("unchecked") void pack(String part, boolean use) throws Exception {
        Object packs = G.call(game, "Minecraft.getResourcePackRepository");
        on(game, () -> {
            G.call(packs, "PackRepository.reload");
            List<String> chosen = new ArrayList<>((Collection<String>) G.call(packs, "PackRepository.getSelectedIds"));
            for (String id : (Collection<String>) G.call(packs, "PackRepository.getAvailableIds")) if (id.contains(part)) { chosen.remove(id); if (use) chosen.add(id); }
            G.call(packs, "PackRepository.setSelected", chosen);
            Look.say("packs " + G.call(packs, "PackRepository.getSelectedIds"));
            return null;
        });
        reload();
    }

    void open(String name) throws Exception {
        on(game, () -> {
            if (G.has("Minecraft.loadLevel")) G.call(game, "Minecraft.loadLevel", name);
            else if (G.has("Minecraft.launchIntegratedServer")) G.call(game, "Minecraft.launchIntegratedServer", name, name, null);
            else {
                Object flows = G.call(game, "Minecraft.createWorldOpenFlows");
                if (G.has("WorldOpenFlows.openWorld")) G.call(flows, "WorldOpenFlows.openWorld", name, (Runnable) () -> Look.say("refused " + name));
                else G.call(flows, "WorldOpenFlows.loadLevel", null, name);
            }
            return null;
        });
    }

    /** Waits until the player can see the world. Answers questions like a player who wants to play. */
    void join(String name) throws Exception {
        Look.say("open " + name);
        // Opening can take the whole time in the thread of the game.
        Thread opening = new Thread(() -> { try { open(name); } catch (Throwable t) { Look.say("open failed " + t); } }, "Look open");
        opening.setDaemon(true);
        opening.start();
        boolean joined = false;
        String last = "";
        while (true) {
            Object screen = screen();
            boolean there = G.get(game, "Minecraft.level") != null && G.get(game, "Minecraft.player") != null;
            if (there && !joined) { joined = true; Look.say("joined"); }
            if (there && screen == null) break;
            if (screen != null && !screen.getClass().getName().equals(last)) Look.say("screen " + (last = screen.getClass().getName()));
            if (G.is(screen, "ConfirmScreen")) {
                Look.say("confirm " + G.any(screen, "Screen.getTitle"));
                on(game, () -> { answer(G.get(screen, "ConfirmScreen.callback")); return null; });
                Thread.sleep(200);
            } else if (G.is(screen, "BackupConfirmScreen")) {
                Look.say("backup " + G.any(screen, "Screen.getTitle"));
                on(game, () -> {
                    Object ready = G.any(screen, "BackupConfirmScreen.onProceed", "BackupConfirmScreen.listener");
                    for (java.lang.reflect.Method m : ready.getClass().getMethods())
                        if (m.getParameterCount() == 2 && m.getParameterTypes()[0] == boolean.class) { m.setAccessible(true); m.invoke(ready, false, false); break; }
                    return null;
                });
                Thread.sleep(200);
            }
            Thread.sleep(5);
        }
        Look.say("playing");
    }

    @SuppressWarnings("unchecked") private static void answer(Object callback) { ((Consumer<Boolean>) callback).accept(true); }

    void command(String... lines) throws Exception {
        Object server = server();
        for (String line : lines) on(server, () -> {
            Object commands = G.call(server, "MinecraftServer.getCommands"), source = G.call(server, "MinecraftServer.createCommandSourceStack");
            G.call(commands, G.has("Commands.performPrefixedCommand") ? "Commands.performPrefixedCommand" : "Commands.performCommand", source, line);
            return null;
        });
    }

    void place(double x, double y, double z, float yaw, float pitch) throws Exception {
        Object player = G.get(game, "Minecraft.player");
        if (player == null) return;
        Object abilities = G.get(player, "Player.abilities");
        G.f("Abilities.mayfly").setBoolean(abilities, true);
        G.f("Abilities.flying").setBoolean(abilities, true);
        G.f("Entity.yRot").setFloat(player, yaw);
        G.f("Entity.xRot").setFloat(player, pitch);
        G.call(player, "Entity.setPos", x, y, z);
        G.call(player, "Entity.setDeltaMovement", 0d, 0d, 0d);
    }

    static double number(String key) { return Double.parseDouble(Look.plan.getProperty(key, "0")); }
}

/** Gives a world its start: the player in the air above its middle, and rules. */
final class Prime extends World {
    void run() throws Exception {
        title();
        Thread.sleep(1500);
        join("source");
        Thread.sleep(2000);
        command(Look.plan.getProperty("commands").split(";"));
        double y = number("y");
        for (int i = 0; i < 20; i++) { on(game, () -> { place(32, y, 0, 0, 25); return null; }); Thread.sleep(200); }
        Thread.sleep(4000);
        on(game, () -> { G.call(game, "Minecraft.stop"); return null; });
        Look.say("stopping");
        Thread.sleep(60000);
    }
}
