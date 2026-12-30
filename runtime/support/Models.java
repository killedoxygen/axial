package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.function.*;
import java.util.stream.Stream;

public final class Models {
    /** Many states share one root. The game's own roots resolve the same way each time. */
    public static <T> void roots(Collection<T> values, Consumer<T> resolve, Class<?>... shared) {
        Set<T> seen = Collections.newSetFromMap(new IdentityHashMap<>(Math.min(4096, values.size())));
        for (T value : values)
            if (value == null || seen.add(value) || !Arrays.asList(shared).contains(value.getClass())) resolve.accept(value);
    }

    /** What the states of one block share while the game bakes them. Everything here belongs to one reload. */
    static final class Shared {
        /** The tests of one condition, for one state definition. */
        private static final class Test {
            final Object definition;
            final Predicate<?> predicate;

            Test(Object definition, Predicate<?> predicate) {
                this.definition = definition;
                this.predicate = predicate;
            }
        }

        private static final class Location {
            final Object block, name;

            Location(Object block, Object name) {
                this.block = block;
                this.name = name;
            }
        }

        /** A part as one bakery made it, in one orientation. */
        private static final class Part {
            final Class<?> baker, sprites;
            final Object rotation, model;

            Part(Object baker, Object sprites, Object rotation, Object model) {
                this.baker = baker.getClass();
                this.sprites = sprites.getClass();
                this.rotation = rotation;
                this.model = model;
            }

            boolean serves(Object baker, Object sprites, Object rotation) {
                return this.baker == baker.getClass() && this.sprites == sprites.getClass() && this.rotation == rotation;
            }
        }

        private final Map<Object, Test> tests = new IdentityHashMap<>();
        private final Map<Object, Part> parts = new IdentityHashMap<>();
        private final Set<Object> asked = Collections.newSetFromMap(new IdentityHashMap<>()), drawn = Collections.newSetFromMap(new IdentityHashMap<>());
        private Map<Object, Collection<Object>> textures = new IdentityHashMap<>();
        /** Where the bakery collects what it cannot find. Some mods ask for each model with a set of its own. */
        private Object missing;
        private final Map<Object, Location> locations = new IdentityHashMap<>();
        private final Map<Object, Choices> choices = new IdentityHashMap<>();
        private volatile List<?> none;
        private int hits;

        synchronized int hits() { return hits; }

        private synchronized Predicate<?> test(Object condition, Object definition) {
            Test known = tests.get(condition);
            if (known == null || known.definition != definition) return null;
            hits++;
            return known.predicate;
        }

        private synchronized void keep(Object condition, Test test) { tests.put(condition, test); }

        private synchronized Object part(Object part, Object baker, Object sprites, Object rotation) {
            Part known = parts.get(part);
            return known != null && known.serves(baker, sprites, rotation) ? known.model : null;
        }

        private synchronized void keep(Object part, Part made) { parts.put(part, made); }

        private synchronized boolean first(Object model, boolean textures) { return (textures ? drawn : asked).add(model); }

        private synchronized Collection<Object> textures(Object model, Object missing) { return this.missing == missing ? textures.get(model) : null; }

        private synchronized void keep(Object model, Object missing, Collection<Object> found) {
            // A map that was large once takes as long to clear each time.
            if (this.missing != missing) textures = new IdentityHashMap<>();
            this.missing = missing;
            textures.put(model, found);
        }

        private synchronized Location location(Object state) { return locations.get(state); }

        private synchronized void name(Object state, Location location) { locations.put(state, location); }

        private synchronized Choices choices(Object definition, Collection<?> states) {
            Choices known = choices.get(definition);
            if (known == null || !known.serves(states)) choices.put(definition, known = new Choices(states));
            return known;
        }
    }

    /** The states of one block, by each property that its variants name. */
    private static final class Choices {
        private final Collection<?> source;
        private final Object[] states;
        private final Map<String, BitSet> known = new HashMap<>();

        Choices(Collection<?> states) {
            this.source = states;
            this.states = states.toArray();
        }

        boolean serves(Collection<?> states) { return source == states; }

        /** Null when a variant names a property twice, because then the last one counts. */
        @SuppressWarnings("unchecked")
        synchronized List<Object> of(Object definition, String variant, MethodHandle test) throws Throwable {
            BitSet found = null;
            Set<String> properties = new HashSet<>();
            for (String part : variant.split(",", -1)) {
                int end = part.indexOf('=');
                if (!properties.add(end < 0 ? part : part.substring(0, end))) return null;
                BitSet fits = known.get(part);
                if (fits == null) {
                    Predicate<Object> one = (Predicate<Object>) test.invoke(definition, part);
                    fits = new BitSet(states.length);
                    for (int i = 0; i < states.length; i++) if (one.test(states[i])) fits.set(i);
                    known.put(part, fits);
                }
                if (found == null) found = (BitSet) fits.clone();
                else found.and(fits);
            }
            List<Object> chosen = new ArrayList<>();
            for (int i = found.nextSetBit(0); i >= 0; i = found.nextSetBit(i + 1)) chosen.add(states[i]);
            return chosen;
        }
    }

    private static boolean own(Object value, Class<?>... types) {
        for (Class<?> type : types) if (value.getClass() == type) return true;
        return false;
    }

    /** One test per condition and state definition. A condition of a mod always runs. */
    public static Predicate<?> compile(Object condition, Object definition, Class<?>[] own, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null || !own(condition, own)) return (Predicate<?>) original.invoke(condition, definition);
        Predicate<?> known = reload.models.test(condition, definition);
        if (known != null) return known;
        Predicate<?> predicate = (Predicate<?>) original.invoke(condition, definition);
        reload.models.keep(condition, new Shared.Test(definition, predicate));
        return predicate;
    }

    public static Object part(Object part, Object baker, Function<?, ?> sprites, Object rotation, Class<?> own, MethodHandle original) throws Throwable {
        Object known = known(part, baker, sprites, rotation, own);
        return known != null ? known : keep(part, baker, sprites, rotation, own, original.invoke(part, baker, sprites, rotation));
    }

    /** Older bakeries also pass the name of the model, which a part leaves alone. */
    public static Object part(Object part, Object baker, Function<?, ?> sprites, Object rotation, Object name, Class<?> own, MethodHandle original) throws Throwable {
        Object known = known(part, baker, sprites, rotation, own);
        return known != null ? known : keep(part, baker, sprites, rotation, own, original.invoke(part, baker, sprites, rotation, name));
    }

    /** The bakery itself already shares every model below a part, whoever asks. */
    private static Object known(Object part, Object baker, Object sprites, Object rotation, Class<?> own) {
        Preparation reload = Preparation.active;
        return reload == null || baker == null || sprites == null || !own(part, own) ? null : reload.models.part(part, baker, sprites, rotation);
    }

    private static Object keep(Object part, Object baker, Object sprites, Object rotation, Class<?> own, Object model) {
        Preparation reload = Preparation.active;
        if (reload != null && baker != null && sprites != null && model != null && own(part, own)) reload.models.keep(part, new Shared.Part(baker, sprites, rotation, model));
        return model;
    }

    /** What a model names, once. The bakery then has all of it or knows that it is missing. */
    @SuppressWarnings("unchecked")
    public static Collection<Object> dependencies(Object model, Class<?>[] own, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        return reload != null && own(model, own) && !reload.models.first(model, false) ? Collections.emptySet() : (Collection<Object>) original.invoke(model);
    }

    /** The textures of a model, once. The bakery then has all of them in its set. */
    public static Collection<Object> materials(Object model, Function<?, ?> models, Set<?> missing, Class<?>[] own, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        return reload != null && own(model, own) && !reload.models.first(model, true) ? Collections.emptySet() : turned(model, models, missing, own, original);
    }

    /** The textures of a model, for every model that shows it. Whoever asks gets all of them. */
    @SuppressWarnings("unchecked")
    public static Collection<Object> turned(Object model, Function<?, ?> models, Set<?> missing, Class<?>[] own, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null || !own(model, own)) return (Collection<Object>) original.invoke(model, models, missing);
        Collection<Object> known = reload.models.textures(model, missing);
        if (known == null) reload.models.keep(model, missing, known = Collections.unmodifiableCollection((Collection<Object>) original.invoke(model, models, missing)));
        return known;
    }

    /** The name of a state, once for each name of its block. */
    public static Object location(Object block, Object state, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null) return original.invoke(block, state);
        Shared.Location known = reload.models.location(state);
        if (known == null || !known.block.equals(block)) reload.models.name(state, known = new Shared.Location(block, original.invoke(block, state)));
        return known.name;
    }

    /** The states that fit a variant, in their order. */
    @SuppressWarnings("unchecked")
    public static Stream<?> variant(Collection<?> states, Object definition, String variant, MethodHandle test) throws Throwable {
        Preparation reload = Preparation.active;
        List<Object> chosen = reload == null || states.size() < 2 ? null : reload.models.choices(definition, states).of(definition, variant, test);
        return chosen != null ? chosen.stream() : ((Collection<Object>) states).stream().filter((Predicate<Object>) test.invoke(definition, variant));
    }

    /** No property has no values, for any state. */
    public static List<?> values(Object state, Collection<?> properties, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null || !properties.isEmpty()) return (List<?>) original.invoke(state, properties);
        if (reload.models.none == null) reload.models.none = (List<?>) original.invoke(state, properties);
        return reload.models.none;
    }
}
