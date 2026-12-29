package look;

import java.lang.reflect.*;
import java.util.*;
import java.util.concurrent.*;

/** After the long flight: everything that asks for many models at once, in the way a player or a machine in the world does it. */
final class Busy {
    private final Speed play;
    private final Object game;
    private final List<Object> stacks = new ArrayList<>();
    private Object player, level;
    private int x, y, z;

    Busy(Speed play) { this.play = play; game = play.game; }

    private interface Step { void run() throws Exception; }

    /** One part that this version or these mods don't allow says so, and the rest goes on. */
    private void part(String name, Step step) {
        play.account(name);
        Look.say(name);
        if (gone()) { Look.say("left the world before " + name); return; }
        try { step.run(); } catch (Throwable t) {
            StringJoiner at = new StringJoiner(" < ");
            for (StackTraceElement frame : t.getStackTrace()) if (at.length() < 700) at.add(frame.getClassName() + "." + frame.getMethodName() + ":" + frame.getLineNumber());
            Look.say("broke " + name + " " + t + " " + t.getCause() + " " + at);
        }
    }

    private boolean gone() {
        try { return G.get(game, "Minecraft.player") == null; } catch (Exception e) { return true; }
    }

    private void mark(String name) { play.notes.add("{\"at\":" + Look.ms() + ",\"mark\":\"" + name.replaceAll("[\\\\\"]", "") + "\"}"); }

    void run() throws Exception {
        player = ((List<?>) G.call(G.call(play.server(), "MinecraftServer.getPlayerList"), "PlayerList.getPlayers")).get(0);
        level = G.any(player, "Entity.level");
        // A long flight goes before the reloads of a play that asks for those alone.
        if (play.number("busy") < 2) things();
        if (play.number("busy") == 3) { part("tabs", this::tabs); close(); }
        if (gone()) return;
        play.fly(true);
        part("flight 1", () -> Thread.sleep(8000));
        part("reload 1", play::reload);
        part("flight 2", () -> Thread.sleep(20000));
        part("reload 2", play::reload);
        part("flight 3", () -> Thread.sleep(20000));
        part("pack", () -> play.pack("look", true));
        part("flight 4", () -> Thread.sleep(20000));
        play.fly(false);
        play.write();
    }

    private void things() throws Exception {
        part("tabs", this::tabs);
        part("chests", this::chests);
        part("search", this::search);
        part("viewer", this::viewer);
        play.write();
        if (gone()) { Look.say("left the world"); return; }
        close();
        Object at = World.on(game, () -> G.call(G.get(game, "Minecraft.player"), "Entity.blockPosition"));
        x = (int) G.call(at, "Vec3i.getX"); y = (int) G.call(at, "Vec3i.getY"); z = (int) G.call(at, "Vec3i.getZ");
        play.command(quiet());
        part("blocks", this::blocks);
        part("falling", this::falling);
        part("pistons", this::pistons);
        part("frames", this::frames);
        play.write();
    }

    private String[] quiet() { return new String[]{"gamerule sendCommandFeedback false", "gamerule send_command_feedback false", "gamerule logAdminCommands false", "gamerule log_admin_commands false"}; }

    private void close() throws Exception {
        World.on(game, () -> { if (play.screen() != null && !gone()) G.call(G.get(game, "Minecraft.player"), "LocalPlayer.closeContainer"); return null; });
        Thread.sleep(300);
    }

    private boolean shows(String type, long ms) throws Exception {
        for (long end = System.currentTimeMillis() + ms; System.currentTimeMillis() < end; Thread.sleep(3)) if (G.is(play.screen(), type)) return true;
        Look.say("no " + type + " but " + play.screen());
        return false;
    }

    private Object inventory() throws Exception {
        World.on(game, () -> { play.show(G.c("InventoryScreen").getConstructors()[0].newInstance((Object) G.get(game, "Minecraft.player"))); return null; });
        return shows("CreativeModeInventoryScreen", 15000) ? play.screen() : null;
    }

    private void select(Object screen, Object tab) throws Exception { World.on(game, () -> { G.call(screen, "CreativeModeInventoryScreen.selectTab", tab); return null; }); }

    /** The first inventory of this world, then one tab after the other. */
    private void tabs() throws Exception {
        mark("tab inventory");
        Object screen = inventory();
        Thread.sleep(1500);
        int count = 0;
        Set<Object> kinds = new LinkedHashSet<>();
        for (Object tab : (Iterable<?>) G.get(null, "BuiltInRegistries.CREATIVE_MODE_TAB")) {
            List<Object> all = new ArrayList<>((Collection<?>) G.call(tab, "CreativeModeTab.getDisplayItems"));
            if (all.isEmpty() || tab == G.call(null, "CreativeModeTabs.searchTab")) continue;
            // What the first page of a tab shows is known then. The chests get the rest.
            if (all.size() > 45) for (Object thing : all.subList(45, all.size())) kinds.add(G.call(thing, "ItemStack.getItem"));
            if (count++ >= 40) continue;
            mark("tab " + count);
            select(screen, tab);
            Thread.sleep(400);
        }
        // A thing from this list can carry enchantments that only the client knows. A plain one has the same model.
        for (Object kind : kinds) stacks.add(G.call(kind, "Item.getDefaultInstance"));
        close();
        Look.say("tabs " + count + " with " + stacks.size() + " more things");
    }

    private Object chest(int number, int of) throws Exception {
        Object box = G.c("SimpleContainer").getConstructor(int.class).newInstance(54), title = G.call(null, "Component.nullToEmpty", "Chest");
        Class<?> maker = G.c("MenuConstructor");
        Object menu = Proxy.newProxyInstance(maker.getClassLoader(), new Class<?>[]{maker}, (self, method, a) -> {
            if (a != null && a.length == 3) return G.call(null, "ChestMenu.sixRows", a[0], a[1], box);
            return method.getName().equals("hashCode") ? (Object) System.identityHashCode(self) : method.getName().equals("equals") ? (Object) (self == a[0]) : "chest";
        });
        for (int i = 0; i < 54 && !stacks.isEmpty(); i++) G.call(box, "SimpleContainer.setItem", i, G.call(stacks.get((int) ((number * 54L + i) * stacks.size() / (of * 54L))), "ItemStack.copy"));
        for (Constructor<?> c : G.c("SimpleMenuProvider").getConstructors()) if (c.getParameterCount() == 2) {
            Object provider = c.newInstance(menu, title);
            World.on(play.server(), () -> G.call(player, "ServerPlayer.openMenu", provider));
            break;
        }
        for (long end = System.currentTimeMillis() + 15000; System.currentTimeMillis() < end; Thread.sleep(3)) if (G.is(play.screen(), "AbstractContainerScreen") && !G.is(play.screen(), "CreativeModeInventoryScreen")) return play.screen();
        throw new Exception("no chest but " + play.screen());
    }

    /** Ten large chests, full of things that nobody has seen yet. */
    private void chests() throws Exception {
        for (int i = 0; i < 10; i++) {
            mark("chest " + i);
            chest(i, 11);
            Thread.sleep(1200);
            close();
        }
    }

    private void mouse(double across, double down) throws Exception {
        Object window = G.get(game, "Minecraft.window"), mouse = G.get(game, "Minecraft.mouseHandler");
        G.f("MouseHandler.xpos").setDouble(mouse, across * (int) G.call(window, "Window.getScreenWidth"));
        G.f("MouseHandler.ypos").setDouble(mouse, down * (int) G.call(window, "Window.getScreenHeight"));
    }

    private long window() throws Exception { return ((Number) G.any(G.get(game, "Minecraft.window"), "Window.getWindow", "Window.handle")).longValue(); }

    /** Turns of the wheel at one place of the screen. */
    private void wheel(int turns, int every, double across, double down) throws Exception {
        long next = System.currentTimeMillis();
        for (int i = 0; i < turns; i++) {
            World.on(game, () -> { mouse(across, down); G.call(G.get(game, "Minecraft.mouseHandler"), "MouseHandler.onScroll", window(), 0d, -1d); return null; });
            Thread.sleep(Math.max(5, (next += every) - System.currentTimeMillis()));
        }
    }

    private void key(int key) throws Exception {
        for (int action = 1; action >= 0; action--) { int a = action; World.on(game, () -> { G.call(G.get(game, "Minecraft.keyboardHandler"), "KeyboardHandler.keyPress", window(), key, 0, a, 0); return null; }); }
    }

    /** All things below each other, twenty rows a second. */
    private void search() throws Exception {
        Object screen = inventory();
        select(screen, G.call(null, "CreativeModeTabs.searchTab"));
        Look.say("search " + ((Collection<?>) G.get(G.get(screen, "AbstractContainerScreen.menu"), "CreativeModeInventoryScreen$ItemPickerMenu.items")).size() + " things");
        Thread.sleep(500);
        wheel(300, 50, .5, .5);
        close();
    }

    /** The list beside a chest and its recipes, for JEI, EMI and REI alike. */
    private void viewer() throws Exception {
        String found = null;
        for (String type : new String[]{"mezz.jei.api.IModPlugin", "dev.emi.emi.api.EmiPlugin", "me.shedaniel.rei.api.client.plugins.REIClientPlugin"}) try { Class.forName(type, false, G.loader); found = found == null ? type : found + " " + type; } catch (ClassNotFoundException none) { }
        Look.say("viewer " + found);
        if (found == null) return;
        chest(10, 11);
        Thread.sleep(1500);
        mark("pages");
        wheel(40, 250, .93, .5);
        for (int i = 0; i < 12; i++) {
            if (!G.is(play.screen(), "AbstractContainerScreen")) { close(); chest(10, 11); Thread.sleep(300); }
            double across = .80 + .17 * (i * 7 % 12) / 11, down = .3 + .4 * (i * 5 % 12) / 11;
            Object before = play.screen();
            World.on(game, () -> { mouse(across, down); return null; });
            Thread.sleep(150);
            mark("recipe " + i);
            key(82);
            Thread.sleep(800);
            Object now = play.screen();
            Look.say("recipe " + i + " " + (now == null ? null : now.getClass().getName()));
            if (now == before || now == null) continue;
            wheel(4, 300, .5, .5);
            key(256);
            Thread.sleep(300);
        }
    }

    /** What nobody can hold, nobody can place. Some of it breaks its own mod without what its item writes. */
    private boolean held(Object block) throws Exception { return G.call(block, "Block.asItem") != G.get(null, "Items.AIR"); }

    private String key(Object registry, Object value) throws Exception { return String.valueOf(G.call(registry, "Registry.getKey", value)); }

    private Object at(int i) throws Exception { return G.c("BlockPos").getConstructor(int.class, int.class, int.class).newInstance(x + 8 + 2 * (i & 15), y - 18 + 2 * (i >> 8 & 7), z - 16 + 2 * (i >> 4 & 15)); }

    /** Two thousand states of blocks, 160 a second, and half of them broken again. */
    private void blocks() throws Exception {
        List<Object> states = new ArrayList<>(), some = new ArrayList<>();
        for (Object state : (Iterable<?>) G.get(null, "Block.BLOCK_STATE_REGISTRY")) if (state != null && held(G.call(state, "BlockBehaviour$BlockStateBase.getBlock"))) states.add(state);
        for (int i = 0; i < 2048; i++) some.add(states.get((int) ((long) i * states.size() / 2048)));
        int[] failed = {0};
        String[] why = {null};
        mark("placing");
        for (int half = 0; half < 2; half++) {
            boolean breaking = half == 1;
            if (breaking) { Thread.sleep(3000); mark("breaking"); }
            long next = System.currentTimeMillis();
            for (int i = 0; i < (breaking ? 1024 : 2048); i += 8) {
                int from = i;
                World.on(play.server(), () -> {
                    for (int k = from; k < from + 8; k++) try {
                        if (breaking) G.call(level, "Level.destroyBlock", at(k), false, null, 512);
                        // Neighbours don't change it, so each state stays as it is.
                        else G.call(level, "Level.setBlock", at(k), some.get(k), 18, 512);
                    } catch (Exception e) { failed[0]++; why[0] = e + " " + some.get(k); }
                    return null;
                });
                Thread.sleep(Math.max(1, (next += 50) - System.currentTimeMillis()));
            }
        }
        Thread.sleep(2000);
        Look.say("blocks of " + states.size() + " states, failed " + failed[0] + " " + why[0]);
    }

    private List<String> names(String registry, int count) throws Exception {
        Object all = G.get(null, registry);
        List<String> found = new ArrayList<>(), some = new ArrayList<>();
        for (Object value : (Iterable<?>) all) if (!registry.endsWith("BLOCK") || held(value)) found.add(key(all, value));
        for (int i = 0; i < count; i++) some.add(found.get((int) (((long) i * found.size() + found.size() / 2) / count)));
        return some;
    }

    private void falling() throws Exception {
        List<String> names = names("BuiltInRegistries.BLOCK", 120);
        for (int i = 0; i < names.size(); i += 4) {
            for (int k = i; k < i + 4; k++) play.command("summon minecraft:falling_block " + (x + 10 + k % 10) + ".5 " + (y + 2) + " " + (z - 10 + k % 21) + ".5 {BlockState:" + (G.has("Gui.screen") ? "\"" + names.get(k) + "\"" : "{Name:\"" + names.get(k) + "\"}") + ",Time:1,DropItem:0b}");
            Thread.sleep(250);
        }
        Thread.sleep(1500);
    }

    private void pistons() throws Exception {
        List<String> names = names("BuiltInRegistries.BLOCK", 121);
        play.command("fill " + (x + 13) + " " + (y - 14) + " " + (z - 13) + " " + (x + 15) + " " + (y - 4) + " " + (z + 13) + " minecraft:air");
        for (int i = 0; i < 24; i++) play.command("setblock " + (x + 14) + " " + (y - 11) + " " + (z - 12 + i) + " minecraft:sticky_piston[facing=up]");
        for (int round = 0; round < 5; round++) {
            for (int i = 0; i < 24; i++) play.command("setblock " + (x + 14) + " " + (y - 10) + " " + (z - 12 + i) + " " + names.get(round * 24 + i));
            Thread.sleep(300);
            for (String power : new String[]{"minecraft:redstone_block", "minecraft:air"}) {
                play.command("fill " + (x + 14) + " " + (y - 12) + " " + (z - 12) + " " + (x + 14) + " " + (y - 12) + " " + (z + 11) + " " + power);
                Thread.sleep(700);
            }
        }
    }

    private void frames() throws Exception {
        List<String> names = names("BuiltInRegistries.ITEM", 128);
        play.command("fill " + (x + 12) + " " + (y - 13) + " " + (z - 9) + " " + (x + 19) + " " + (y - 2) + " " + (z + 9) + " minecraft:air", "fill " + (x + 20) + " " + (y - 13) + " " + (z - 9) + " " + (x + 20) + " " + (y - 2) + " " + (z + 9) + " minecraft:stone");
        for (int i = 0; i < names.size(); i++) {
            play.command("summon minecraft:item_frame " + (x + 19) + " " + (y - 11 + i / 16) + " " + (z - 8 + i % 16) + " {Facing:4b,Fixed:1b,Item:{id:\"" + names.get(i) + "\",Count:1b,count:1}}");
            if (i % 16 == 15) Thread.sleep(200);
        }
        Thread.sleep(2000);
    }
}
