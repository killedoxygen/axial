package axial;

import java.lang.invoke.MethodHandle;
import java.util.Arrays;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;

/** Older games already made the states. Index their map once per definition. */
public final class Neighbors {
    private final Map<?, ?> source;
    private final Object[] keys;
    private final Object[][] axes;
    private final Object[] states;
    private Object[][][] graph;
    private Object table;
    private int next;

    private Neighbors(Map<? extends Map<?, ?>, ?> variants, MethodHandle choices,
                      MethodHandle empty, boolean usesTable) throws Throwable {
        source = variants;
        keys = variants.keySet().iterator().next().keySet().toArray();
        axes = new Object[keys.length][];
        states = variants.values().toArray();
        int[] widths = new int[keys.length];
        int count = 1;
        for (int p = 0; p < keys.length; p++) {
            Collection<?> values = (Collection<?>) choices.invoke(keys[p]);
            if (values.size() < 2 || count > states.length / values.size()) return;
            widths[p] = values.size();
            count *= widths[p];
            axes[p] = values.toArray();
        }
        if (count != states.length || !ordered(variants)) return;
        if (usesTable) {
            // Bound the entire dense table, including unreachable cells.
            Set<Object> columns = new LinkedHashSet<>();
            for (Object[] axis : axes) Collections.addAll(columns, axis);
            if ((long) columns.size() * keys.length * count > 1_048_576) return;
            table = empty.invoke(Arrays.asList(keys), columns);
        }
        graph = States.transitions(states, widths);
    }

    private boolean ordered(Map<? extends Map<?, ?>, ?> variants) {
        int i = 0;
        for (Map<?, ?> tuple : variants.keySet()) {
            int value = i++;
            if (tuple.size() != keys.length) return false;
            for (int p = keys.length - 1; p >= 0; p--) {
                int width = axes[p].length;
                if (!axes[p][value % width].equals(tuple.get(keys[p]))) return false;
                value /= width;
            }
        }
        return true;
    }

    public static Object build(Object state, Map<? extends Map<?, ?>, ?> variants, MethodHandle choices,
                               MethodHandle empty, MethodHandle copy, MethodHandle put) throws Throwable {
        if (!Support.building() || variants.size() < 2 || variants.size() > States.MAX_STATES) return null;
        Neighbors set = Support.neighbors;
        if (set == null || set.source != variants) {
            set = new Neighbors(variants, choices, empty, copy != null);
            Support.neighbors = set;
        }
        if (set.graph == null || set.next == set.states.length || set.states[set.next] != state) return null;
        return set.populate(set.next++, empty, copy, put);
    }

    @SuppressWarnings("unchecked")
    private Object populate(int id, MethodHandle empty, MethodHandle copy, MethodHandle put) throws Throwable {
        Object[][] rows = graph[id];
        if (table == null) {
            Map<Object, Object> result = (Map<Object, Object>) empty.invoke(keys.length);
            for (int p = 0; p < keys.length; p++) result.put(keys[p], rows[p]);
            return result;
        }
        // ArrayTable copies the immutable key indices. Every state owns its own cells.
        Object result = copy.invoke(table);
        for (int p = 0; p < keys.length; p++) {
            for (int k = 0; k < rows[p].length; k++) {
                Object target = rows[p][k];
                if (target != states[id]) put.invoke(result, keys[p], axes[p][k], target);
            }
        }
        return result;
    }
}
