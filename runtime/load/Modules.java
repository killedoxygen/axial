package axial.load;

import java.io.*;
import java.lang.invoke.*;
import java.lang.module.*;
import java.lang.reflect.*;
import java.nio.ByteBuffer;
import java.util.*;
import java.util.stream.*;

/**
 * Which modules of a layer read which others. A module without a description reads all others and passes on those like
 * itself. Java follows that again for every pair of them, which takes seconds with hundreds of mods, so the run that
 * linked them keeps its answer. This class stands alone: other modules of a loader get their own copy.
 */
public final class Modules {
    private Modules() {}

    /** The modules of every layer above, in an order that only depends on their names. */
    private static List<ResolvedModule> above(List<Configuration> parents) {
        var layers = new ArrayList<>(parents);
        for (int i = 0; i < layers.size(); i++) for (var next : layers.get(i).parents()) if (!layers.contains(next)) layers.add(next);
        return layers.stream().flatMap(layer -> sorted(layer.modules())).toList();
    }

    private static Stream<ResolvedModule> sorted(Set<ResolvedModule> modules) { return modules.stream().sorted(Comparator.comparing(ResolvedModule::name)); }

    private static String question(Collection<String> own, List<ResolvedModule> above) {
        return "modules " + String.join(" ", new TreeSet<>(own)) + " / " + above.stream().map(ResolvedModule::name).collect(Collectors.joining(" "));
    }

    public static String question(Configuration layer) { return question(layer.modules().stream().map(ResolvedModule::name).toList(), above(layer.parents())); }

    public static byte[] answer(Configuration layer) throws IOException {
        var all = Stream.concat(sorted(layer.modules()), above(layer.parents()).stream()).toList();
        var answer = new ByteArrayOutputStream();
        var out = new DataOutputStream(answer);
        for (var module : all.subList(0, layer.modules().size())) {
            var reads = module.reads();
            byte[] bits = IntStream.range(0, all.size()).filter(i -> reads.contains(all.get(i))).collect(BitSet::new, BitSet::set, BitSet::or).toByteArray();
            out.writeInt(bits.length);
            out.write(bits);
        }
        return answer.toByteArray();
    }

    /** In place of Java's method with this name. */
    public static Configuration resolveAndBind(ModuleFinder before, List<Configuration> parents, ModuleFinder after, Collection<String> roots) {
        var above = above(parents);
        var answer = Found.about(question(roots, above));
        if (answer != null) try {
            return layer(new TreeSet<>(roots).stream().map(name -> before.find(name).orElseThrow()).toList(), parents, above, answer);
        } catch (Throwable unknown) { /* Java also has the words for what is wrong. */ }
        return Configuration.resolveAndBind(before, parents, after, roots);
    }

    private static Configuration layer(List<ModuleReference> references, List<Configuration> parents, List<ResolvedModule> above, ByteBuffer answer) throws Throwable {
        trusted().findVirtual(Module.class, "implAddOpens", MethodType.methodType(void.class, String.class, Module.class))
            .invoke(Object.class.getModule(), "java.lang.module", Modules.class.getModule());
        var create = Configuration.class.getDeclaredConstructor();
        create.setAccessible(true);
        var layer = create.newInstance();
        var resolve = ResolvedModule.class.getDeclaredConstructor(Configuration.class, ModuleReference.class);
        resolve.setAccessible(true);
        var all = new ArrayList<ResolvedModule>();
        for (var reference : references) all.add(resolve.newInstance(layer, reference));
        var own = List.copyOf(all);
        all.addAll(above);
        var sets = new HashMap<BitSet, Set<ResolvedModule>>();
        var graph = new HashMap<ResolvedModule, Set<ResolvedModule>>();
        for (var module : own) {
            byte[] bits = new byte[answer.getInt()];
            answer.get(bits);
            graph.put(module, sets.computeIfAbsent(BitSet.valueOf(bits), reads -> reads.stream().mapToObj(all::get).collect(Collectors.toUnmodifiableSet())));
        }
        set(layer, "parents", List.copyOf(parents));
        set(layer, "graph", graph);
        set(layer, "modules", Set.copyOf(own));
        set(layer, "nameToModule", own.stream().collect(Collectors.toUnmodifiableMap(ResolvedModule::name, module -> module)));
        var target = field(Configuration.class, "targetPlatform");
        for (var parent : parents) if (target.get(parent) != null) target.set(layer, target.get(parent));
        return layer;
    }

    private static void set(Configuration layer, String name, Object value) throws ReflectiveOperationException { field(Configuration.class, name).set(layer, value); }

    private static Field field(Class<?> type, String name) throws ReflectiveOperationException {
        var field = type.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    /** Most versions of a loader open this for themselves. The others take it in the same way. */
    private static MethodHandles.Lookup trusted() throws ReflectiveOperationException {
        var all = MethodHandles.Lookup.class.getDeclaredField("IMPL_LOOKUP");
        try {
            all.setAccessible(true);
            return (MethodHandles.Lookup) all.get(null);
        } catch (InaccessibleObjectException closed) {
            var type = Class.forName("sun.misc.Unsafe");
            var unsafe = field(type, "theUnsafe").get(null);
            Object base = type.getMethod("staticFieldBase", Field.class).invoke(unsafe, all), at = type.getMethod("staticFieldOffset", Field.class).invoke(unsafe, all);
            return (MethodHandles.Lookup) type.getMethod("getObject", Object.class, long.class).invoke(unsafe, base, at);
        }
    }
}
