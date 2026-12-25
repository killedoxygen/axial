package axial.runtime;

import java.lang.invoke.*;
import java.lang.reflect.Field;
import java.util.*;

/**
 * The states that one state can turn into. States that differ in a single property share its row, and the
 * positions of properties and values belong to the whole block.
 */
public final class Neighbours {
    private static final MethodHandle FILLED = MethodHandles.dropArguments(MethodHandles.constant(Object.class, null), 0, Object.class, Object.class)
        .asType(MethodType.methodType(void.class, Object.class, Object.class));
    private static final Map<Class<?>, MethodHandle> tables = Collections.synchronizedMap(new IdentityHashMap<>());
    private final Map<Object, Integer> keys;
    private final Map<Object, Integer>[] values;
    private final Object[][] rows;

    private Neighbours(Map<Object, Integer> keys, Map<Object, Integer>[] values, Object[][] rows) {
        this.keys = keys;
        this.values = values;
        this.rows = rows;
    }

    /** One result per state. The last property varies fastest, by the given strides. */
    public static Neighbours[] of(Object[] keys, Object[][] domains, int[] stride, Object[] states) {
        @SuppressWarnings("unchecked") Map<Object, Integer>[] values = new Map[keys.length];
        for (int d = 0; d < keys.length; d++) values[d] = positions(domains[d]);
        Map<Object, Integer> axes = positions(keys);
        Neighbours[] all = new Neighbours[states.length];
        for (int i = 0; i < states.length; i++) {
            Object[][] rows = new Object[keys.length][];
            for (int d = 0; d < keys.length; d++) {
                int position = i / stride[d] % domains[d].length;
                if (position > 0) {
                    rows[d] = all[i - position * stride[d]].rows[d];
                    continue;
                }
                rows[d] = new Object[domains[d].length];
                for (int k = 0; k < rows[d].length; k++) rows[d][k] = states[i + k * stride[d]];
            }
            all[i] = new Neighbours(axes, values, rows);
        }
        return all;
    }

    /**
     * A way to give a state its finished table, or null when its class fills the table in its own way. The game has
     * two such classes and a thousand blocks.
     */
    public static MethodHandle tables(Object state, Class<?> owner, String field, Class<?> table, String fill) {
        MethodHandle known = tables.get(state.getClass());
        if (known != null) return known == FILLED ? null : known;
        MethodHandle set = FILLED;
        try {
            Field own = owner.getDeclaredField(field);
            own.setAccessible(true);
            if (own.getType() == table && own.get(state) == null && state.getClass().getMethod(fill, Map.class).getDeclaringClass() == owner)
                set = MethodHandles.lookup().unreflectSetter(own).asType(FILLED.type());
        } catch (ReflectiveOperationException | RuntimeException unavailable) { /* The game fills it. */ }
        tables.put(state.getClass(), set);
        return set == FILLED ? null : set;
    }

    public static void set(MethodHandle tables, Object state, Object table) {
        try {
            tables.invokeExact(state, table);
        } catch (Throwable never) {
            throw new IllegalStateException(never);
        }
    }

    private static Map<Object, Integer> positions(Object[] items) {
        Map<Object, Integer> positions = new HashMap<>(items.length * 2);
        for (int i = 0; i < items.length; i++) positions.put(items[i], i);
        return positions;
    }

    /** Null for an unknown value, and also for the state itself, which the original table left out. */
    public static Object get(Neighbours from, Object key, Object value, Object state) {
        Integer axis = from.keys.get(key);
        Integer position = axis == null ? null : from.values[axis].get(value);
        Object found = position == null ? null : from.rows[axis][position];
        return found == state ? null : found;
    }
}
