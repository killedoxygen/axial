package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BiConsumer;

/**
 * One thread owns the models of the first reload and turns them into faces, one after another. Idle workers follow the
 * same list and make the faces of the game's own models before their turn comes. The owner still builds every model
 * itself and takes a face only for the same inputs.
 */
public final class Quads {
    private static final int SLICE = 32, HELPERS = 3;
    /** A model that somebody makes already. */
    private static final Faces TAKEN = new Faces();
    /** Baking no longer changes a model for a moment. Another thread can bake the same one. */
    private static volatile boolean apart;
    /** What a helper makes now. */
    private static final ThreadLocal<Faces> ahead = new ThreadLocal<>();

    /** A model in one orientation. */
    private static final class Key {
        final Object model, turn;
        final boolean locked;

        Key(Object model, Object turn, boolean locked) {
            this.model = model;
            this.turn = turn;
            this.locked = locked;
        }

        @Override public int hashCode() { return System.identityHashCode(model) * 31 + System.identityHashCode(turn) + (locked ? 1 : 0); }

        @Override public boolean equals(Object other) {
            return other instanceof Key && ((Key) other).model == model && ((Key) other).turn == turn && ((Key) other).locked == locked;
        }
    }

    /** The faces of one model in the order in which it asks for them, each behind what it was made from. */
    private static final class Faces {
        final List<Object> made = new ArrayList<>();
        int next;
        boolean incomplete;

        Object take(Object face, Object sprite, Object direction) {
            if (next == made.size() || made.get(next) != face || made.get(next + 1) != sprite || made.get(next + 2) != direction) return null;
            next += 4;
            return made.get(next - 1);
        }
    }

    /** Everything that reads the models of the bakery. */
    private static final class Roots {
        final Object[] models;
        final Object upright, sprites;
        final Map<?, ?> named;
        final Class<?> model, variants, parts;
        final MethodHandle single, every, location, turn, locked, elements, sides, texture, material, sprite;

        Roots(Object[] models, Object upright, Map<?, ?> named, Object sprites, Class<?>[] types, MethodHandle[] readers) {
            this.models = models;
            this.upright = upright;
            this.named = named;
            this.sprites = sprites;
            model = types[0];
            variants = types[1];
            parts = types[2];
            single = readers[0];
            every = readers[1];
            location = readers[2];
            turn = readers[3];
            locked = readers[4];
            elements = readers[5];
            sides = readers[6];
            texture = readers[7];
            material = readers[8];
            sprite = readers[9];
        }

        Key key(Object model, Object state) throws Throwable { return new Key(model, turn.invoke(state), (boolean) locked.invoke(state)); }

        Object sprite(Object model, Object face) throws Throwable {
            Object material = this.material.invoke(model, texture.invoke(face));
            return sprite.type().parameterCount() == 2 ? sprite.invoke(sprites, material) : sprite.invoke(sprites, null, material);
        }
    }

    private final Map<Key, Faces> faces = new ConcurrentHashMap<>();
    private final AtomicInteger next = new AtomicInteger();
    volatile Executor workers;
    private Roots roots;
    private Thread owner;
    private boolean started;
    /** The last model that listed its elements, the orientation of the last face and what helpers made for both. */
    private Object listed, state;
    private Faces current;

    /** The game is about to bake these models. Helpers ask for sprites only with a function that this class of the game made. */
    public static Set<?> roots(Map<?, ?> models, Object upright, Map<?, ?> named, Object sprites, Class<?>[] types, MethodHandle[] readers, Class<?> maker) {
        Preparation reload = Preparation.active;
        if (reload != null && (maker == null || sprites.getClass().getName().startsWith(maker.getName() + "$"))) {
            Set<Object> known = Collections.newSetFromMap(new IdentityHashMap<>());
            List<Object> distinct = new ArrayList<>();
            for (Object root : models.values()) if (root != null && known.add(root)) distinct.add(root);
            reload.quads.roots = new Roots(distinct.toArray(), upright, named, sprites, types, readers);
            reload.quads.owner = Thread.currentThread();
        }
        return models.keySet();
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    public static void each(Map<?, ?> models, BiConsumer<?, ?> bake, Object upright, Map<?, ?> named, Object sprites, Class<?>[] types, MethodHandle[] readers, Class<?> maker) {
        roots(models, upright, named, sprites, types, readers, maker);
        ((Map) models).forEach(bake);
    }

    public static void apart() { apart = true; }

    private static Quads own() {
        Preparation reload = Preparation.active;
        return reload != null && reload.quads.owner == Thread.currentThread() ? reload.quads : null;
    }

    /** The faces that follow most likely belong to this model. */
    public static void listed(Object model) {
        Quads quads = own();
        if (quads != null) quads.listed = model;
    }

    /** The bakery notes each texture that it misses. That stays with the owner of the models. */
    public static boolean missing(Object textures, Object model, Object material, MethodHandle original) throws Throwable {
        Faces helper = ahead.get();
        if (helper == null) return (boolean) original.invoke(textures, model, material);
        return helper.incomplete = true;
    }

    public static Object face(Object bakery, Object from, Object to, Object face, Object sprite, Object direction, Object state, Object turn, boolean shade,
                              MethodHandle bake, MethodHandle original) throws Throwable {
        Quads quads = own();
        Object ready = quads == null ? null : quads.take(face, sprite, direction, state, bake);
        return ready != null ? ready : original.invoke(bakery, from, to, face, sprite, direction, state, turn, shade);
    }

    /** Older bakeries also name the model for their warnings. */
    public static Object face(Object bakery, Object from, Object to, Object face, Object sprite, Object direction, Object state, Object turn, boolean shade, Object name,
                              MethodHandle bake, MethodHandle original) throws Throwable {
        Quads quads = own();
        Object ready = quads == null ? null : quads.take(face, sprite, direction, state, bake);
        return ready != null ? ready : original.invoke(bakery, from, to, face, sprite, direction, state, turn, shade, name);
    }

    private Object take(Object face, Object sprite, Object direction, Object state, MethodHandle bake) throws Throwable {
        // The first face shows whether it was baked apart.
        if (!started) {
            if (apart && workers != null) {
                started = true;
                for (int i = Math.min(HELPERS, Runtime.getRuntime().availableProcessors() - 1); i > 0; i--) workers.execute(() -> follow(bake));
            }
            return null;
        }
        if (listed != null) {
            current = faces.put(roots.key(listed, state), TAKEN);
            this.state = state;
            listed = null;
        }
        Object ready = current == null || current == TAKEN || this.state != state ? null : current.take(face, sprite, direction);
        if (ready == null) current = null;
        return ready;
    }

    private void follow(MethodHandle bake) {
        try {
            for (int from; Preparation.active != null && (from = next.getAndAdd(SLICE)) < roots.models.length;)
                for (int i = from; i < Math.min(from + SLICE, roots.models.length); i++) {
                    Object root = roots.models[i];
                    if (root.getClass() == roots.model) prepare(root, roots.upright, null, bake);
                    else for (Object many : root.getClass() == roots.variants ? Collections.singleton(root)
                            : root.getClass() == roots.parts ? (Collection<?>) roots.every.invoke(root) : Collections.emptySet())
                        for (Object variant : (List<?>) roots.single.invoke(many)) {
                            Object location = roots.location.invoke(variant), model = roots.named.get(location);
                            if (model != null && model.getClass() == roots.model) prepare(model, variant, location, bake);
                        }
                }
        } catch (Throwable failure) {
            // The owner meets the same model and reports it.
        } finally {
            ahead.remove();
        }
    }

    private void prepare(Object model, Object state, Object location, MethodHandle bake) throws Throwable {
        Key key = roots.key(model, state);
        if (faces.putIfAbsent(key, TAKEN) != null) return;
        Faces faces = new Faces();
        ahead.set(faces);
        for (Object element : (List<?>) roots.elements.invoke(model)) {
            Map<?, ?> sides = (Map<?, ?>) roots.sides.invoke(element);
            for (Object direction : sides.keySet()) {
                Object face = sides.get(direction), sprite = roots.sprite(model, face);
                if (faces.incomplete) return;
                Collections.addAll(faces.made, face, sprite, direction, bake.type().parameterCount() == 5 ? bake.invoke(element, face, sprite, direction, state)
                    : bake.invoke(element, face, sprite, direction, state, location));
            }
        }
        if (!faces.made.isEmpty()) this.faces.put(key, faces);
    }
}
