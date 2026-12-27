package axial.load;

import java.io.IOException;
import java.net.URL;
import java.nio.file.*;
import java.util.*;
import java.util.function.*;
import java.util.zip.*;
import org.objectweb.asm.tree.ClassNode;
import org.spongepowered.asm.mixin.extensibility.*;

/** Plays the part of Mixin, whose state these classes read by name. The plugins are real ones for its interface. */
public final class TestPlugins {
    public static final class Lock {
        int held;
        public Lock push() { held++; return this; }
        public Lock pop() { held--; return this; }
    }

    private static final class Environment {
        final Object transformer = new Object();
        String phase = "DEFAULT";
        public Object getActiveTransformer() { return transformer; }
        public String getPhase() { return phase; }
    }

    private static class Config {
        final String name, mixinPackage;
        final Map<String, List<?>> mixinMapping = new HashMap<>();
        Object plugin;
        Config(String name, IMixinConfigPlugin plugin) { this.name = name; this.plugin = plugin; mixinPackage = name == null ? null : name + "."; }
        IMixinConfigPlugin plugin() { return (IMixinConfigPlugin) plugin; }
        @Override public String toString() { return name; }
    }

    /** Newer versions put a handle in between. */
    private static final class Handled extends Config {
        private static final class Handle {
            final IMixinConfigPlugin plugin;
            Handle(IMixinConfigPlugin plugin) { this.plugin = plugin; }
        }
        private final Object plugin;
        Handled(String name, IMixinConfigPlugin plugin) { super(name, plugin); this.plugin = new Handle(plugin); }
        @Override IMixinConfigPlugin plugin() { return ((Handle) plugin).plugin; }
    }

    private static final class Processor {
        final Lock lock = new Lock();
        final List<Config> configs = new ArrayList<>();
        final List<Config> waiting, pendingConfigs = new ArrayList<>();
        Object currentEnvironment;

        Processor(Config... configs) { waiting = new ArrayList<>(List.of(configs)); }

        private void selectConfigs(Environment environment) {
            assert lock.held == 1;
            // The class of a plugin comes through Mixin as well.
            synchronized (environment.transformer) {}
            pendingConfigs.addAll(waiting);
            waiting.clear();
        }

        private void checkSelect(Environment environment) {
            assert lock.held == 1;
            if (currentEnvironment != environment) prepare(environment);
        }

        /** What Mixin asks while it prepares, in its order. */
        void prepare(Environment environment) {
            for (var config : pendingConfigs) if (config.plugin() != null) for (String target : List.of("Game", "Other")) config.plugin().shouldApplyMixin(target, config.name + ".Mixin");
            for (var config : pendingConfigs) if (config.plugin() != null) config.plugin().acceptTargets(new HashSet<>(Set.of("Game")), Set.of("Other"));
            for (var config : pendingConfigs) if (config.plugin() != null) config.plugin().getMixins();
            currentEnvironment = environment;
            configs.addAll(pendingConfigs);
            pendingConfigs.clear();
        }
    }

    private static final class Plugin implements IMixinConfigPlugin {
        Predicate<String> applies = "Game"::equals;
        Consumer<Set<String>> accepts = targets -> {};
        List<String> brings;
        int asked, accepted, brought;

        public void onLoad(String name) {}
        public String getRefMapperConfig() { return null; }
        public boolean shouldApplyMixin(String target, String mixin) { asked++; return applies.test(target); }
        public void acceptTargets(Set<String> own, Set<String> others) { accepted++; accepts.accept(others); }
        public List<String> getMixins() { brought++; return brings; }
        public void preApply(String name, ClassNode node, String mixin, IMixinInfo info) {}
        public void postApply(String name, ClassNode node, String mixin, IMixinInfo info) {}
    }

    private static Processor processor(Consumer<Plugin> first, Consumer<Plugin> second) {
        var plugins = List.of(new Plugin(), new Plugin());
        plugins.get(1).brings = List.of("Extra");
        first.accept(plugins.get(0));
        second.accept(plugins.get(1));
        return new Processor(new Config("first", plugins.get(0)), new Config("plain", null) , new Handled("second", plugins.get(1)));
    }

    private static byte[] record(Processor processor) throws Exception {
        var environment = new Environment();
        var plugins = new Plugins();
        var configs = List.copyOf(processor.waiting);
        try {
            plugins.listen(environment, processor);
            assert processor.currentEnvironment != null;
        } catch (IllegalStateException refused) { /* Mixin reports it. */ }
        byte[] answers = plugins.answers();
        for (var config : configs) assert config.plugin() == null || config.plugin() instanceof Plugin;
        assert processor.lock.held == 0;
        return answers;
    }

    /** Mixin's list of loaded classes no longer takes a class that no archive has, and is otherwise as before. */
    private static void spares() throws Exception {
        var tracker = new org.spongepowered.asm.service.modlauncher.ModLauncherClassTracker();
        var handlers = new ArrayList<Object>(List.of(tracker));
        Decisions.spare(handlers);
        var handler = (org.spongepowered.asm.launch.IClassProcessor) handlers.get(0);
        var type = org.objectweb.asm.Type.getObjectType("mod/Type");
        assert handler.handlesClass(type, true, "classloading") == null && tracker.handlesClass(type, true, "classloading") != null;
        assert handler.handlesClass(type, false, "classloading").equals(tracker.handlesClass(type, false, "classloading"));
        handler.processClass(null, null, type, "classloading");
        assert tracker.isClassLoaded("mod.Type");
        tracker.registerInvalidClass("mod.Type");
        try {
            handler.handlesClass(type, true, "classloading");
            throw new AssertionError();
        } catch (NoClassDefFoundError expected) { /* Mixin's own refusal. */ }
    }

    /** A config that comes after linking changes its targets and its own classes. Those from before change nothing more. */
    private static void late(Processor processor) throws Exception {
        assert !Configs.late("Game");
        Configs.follow(processor);
        processor.prepare(new Environment());
        assert !Configs.late("Game") && !Configs.late("first.Mixin");
        var config = new Config("late", null);
        config.mixinMapping.put("mod.Type", List.of());
        processor.configs.add(0, config);
        processor.configs.add(new Config(null, null));
        assert Configs.late("mod.Type") && Configs.late("late.Accessor") && !Configs.late("Game") && Configs.late("mod.Type$Inner$1") && !Configs.late("mod.Types");
    }

    /** A game with other mods leaves every class to the loader that its mixins change in another way. */
    private static void others() {
        byte[] there = Decisions.write(Map.of("Same", "a", "Other", "b", "Gone", "c"));
        assert Decisions.differences(Decisions.write(Map.of("Same", "a", "Other", "x", "New", "d")), there).equals(Set.of("Other", "Gone", "New"));
        Decisions.transformers.add("another");
        assert Decisions.differences(Decisions.write(Map.of()), there) == null;
        Decisions.transformers.remove("another");
    }

    /** A plugin can start threads. One that loads a class holds the first lock of Mixin and waits for the second. */
    private static void order(Processor processor) throws Exception {
        var environment = new Environment();
        var listener = new Thread(() -> {
            try {
                new Plugins().listen(environment, processor);
            } catch (ReflectiveOperationException failure) {
                throw new AssertionError(failure);
            }
        });
        var loader = new Thread(() -> {
            synchronized (environment.transformer) {
                listener.start();
                while (listener.getState() != Thread.State.BLOCKED) Thread.onSpinWait();
                synchronized (processor) {}
            }
        });
        listener.setDaemon(true);
        loader.setDaemon(true);
        loader.start();
        loader.join(10_000);
        assert !loader.isAlive() : "a class waits for the plugins, and they wait for the class";
        listener.join();
    }

    /** ModLauncher loads the connectors of mods before the last phase, in which most configs begin. */
    private static void phases(Processor processor, byte[] answers) throws Exception {
        var early = new Environment();
        early.phase = "PREINIT";
        processor.currentEnvironment = early;
        assert !Decisions.last(early) && !Configs.prepared(processor);
        assert Plugins.repeat(new Environment(), processor, answers);
    }

    /** Archives inside an archive have its folder, and a loader can name each of them in several ways. */
    private static void sources(Path folder) throws Exception {
        Path mods = Files.createDirectory(folder.resolve("sources")).toRealPath(), mod = mods.resolve("a #1 100%25+ ü.jar"), foreign = folder.resolve("foreign.jar");
        for (Path archive : List.of(mod, foreign)) try (var zip = new ZipOutputStream(Files.newOutputStream(archive))) {
            zip.putNextEntry(new ZipEntry("inner!/file"));
            zip.putNextEntry(new ZipEntry("nested ü.jar"));
            var nested = new ZipOutputStream(zip);
            nested.putNextEntry(new ZipEntry("file"));
            nested.finish();
        }
        System.setProperty("axial.sources", mods.toString());
        Link.bind();
        for (Path archive : List.of(mod, foreign)) try (var files = FileSystems.newFileSystem(archive); var nested = FileSystems.newFileSystem(files.getPath("nested ü.jar"))) {
            for (Path source : List.of(archive, files.getPath("/"), files.getPath("inner!"), nested.getPath("/"), nested.getPath("file"))) {
                boolean bound = true;
                try {
                    Link.requireBound(source);
                } catch (IOException refusal) {
                    assert refusal.getMessage().equals("UNBOUND_SOURCE foreign.jar") : refusal;
                    bound = false;
                }
                assert bound == (archive == mod) : source;
            }
        }
        var address = mod.toUri().toURL();
        for (var source : List.of(address, new URL("jar:" + address + "!/"), new URL("jar:" + address + "!/inner")))
            assert Files.isSameFile(Link.file(source).toPath(), mod) : source;
        var plain = new java.io.File("a mod.jar").getAbsoluteFile();
        assert Link.file(plain.toURL()).equals(plain);
        assert Link.file(new URL("jrt:/java.base")) == null;
    }

    public static void verify(Path folder) throws Exception {
        sources(folder);
        spares();
        others();
        // Nothing here has the launcher of any loader.
        Decisions.mixins = ClassLoader.getPlatformClassLoader();
        Consumer<Plugin> same = plugin -> {};
        order(processor(same, same));
        byte[] answers = record(processor(same, same));
        assert answers.length > 0;
        phases(processor(same, same), answers);
        var again = processor(same, same);
        var plugins = again.waiting.stream().map(Config::plugin).filter(Objects::nonNull).toList();
        assert Plugins.repeat(new Environment(), again, answers);
        // Mixin can still prepare by itself, and nothing of it ran.
        assert again.currentEnvironment == null && again.pendingConfigs.size() == 3 && again.lock.held == 0;
        assert plugins.stream().allMatch(plugin -> ((Plugin) plugin).asked == 2);
        assert !Plugins.repeat(new Environment(), again, new byte[0]);
        var changes = List.<Consumer<Plugin>>of(
            plugin -> plugin.applies = target -> true,
            plugin -> plugin.applies = target -> { throw new IllegalStateException(); },
            plugin -> plugin.brings = List.of("Extra", "More"),
            plugin -> plugin.accepts = targets -> targets.contains("Game"));
        for (int i = 0; i < changes.size(); i++) for (boolean first : new boolean[]{true, false}) {
            var other = processor(first ? changes.get(i) : same, first ? same : changes.get(i));
            try {
                assert !Plugins.repeat(new Environment(), other, answers) : i;
                // No thread of a plugin can make Mixin read its classes first.
                assert other.currentEnvironment != null : i;
            } catch (IllegalStateException refused) {
                assert i == 1;
            }
        }
        for (int i : new int[]{1, 3}) assert record(processor(changes.get(i), same)).length == 0;
        assert !Plugins.repeat(new Environment(), new Processor(new Config("first", new Plugin())), answers);
        var prepared = processor(same, same);
        prepared.currentEnvironment = new Environment();
        assert !Plugins.repeat(new Environment(), prepared, answers) && record(prepared).length == 0;
        assert Decisions.prepared();
        Decisions.waiting = again;
        assert !Decisions.prepared();
        late(again);
        // A plugin can do more than answer. Mixin has read its classes by now, and nobody was asked twice.
        for (var plugin : plugins) assert ((Plugin) plugin).asked == 2 && ((Plugin) plugin).accepted == 1 && ((Plugin) plugin).brought == 1;
        assert again.configs.stream().map(Config::plugin).filter(Objects::nonNull).toList().equals(plugins);
        assert Decisions.prepared();
    }
}
