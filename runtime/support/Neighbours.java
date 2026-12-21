package axial.runtime;

import java.util.*;

/**
 * The states that one state can turn into. States that differ in a single property share its row, and the
 * positions of properties and values belong to the whole block.
 */
public final class Neighbours {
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
