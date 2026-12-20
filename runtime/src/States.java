package axial;

import java.lang.invoke.MethodHandle;
import java.lang.reflect.Array;
import java.util.List;

/** Build a Cartesian state graph without looking up property lists in maps. */
public final class States {
    static final int MAX_STATES = 65536;

    public static Object[] build(List<? extends List<? extends Comparable<?>>> choices,
                                Object owner, Object factory, Object[] keys, Class<?> stateType,
                                MethodHandle index, MethodHandle create, MethodHandle initialize) throws Throwable {
        if (!Support.building()) return null;
        int count = 1;
        int dimensions = keys.length;
        // Reject unsupported layouts before invoking a single state factory.
        if (dimensions < 2 || dimensions != choices.size()) return null;
        int[] widths = new int[dimensions];
        for (int p = 0; p < dimensions; p++) {
            List<? extends Comparable<?>> values = choices.get(p);
            if (values.size() < 2 || count > MAX_STATES / values.size()) return null;
            for (int i = 0; i < values.size(); i++)
                if ((int) index.invoke(keys[p], values.get(i)) != i) return null;
            widths[p] = values.size();
            count *= widths[p];
        }

        // The last property changes fastest, matching the game's registry order.
        Object[] states = (Object[]) Array.newInstance(stateType, count);
        for (int i = 0; i < count; i++) {
            int value = i;
            Comparable<?>[] tuple = new Comparable<?>[dimensions];
            for (int p = dimensions - 1; p >= 0; p--) {
                tuple[p] = choices.get(p).get(value % widths[p]);
                value /= widths[p];
            }
            states[i] = create.invoke(factory, owner, keys, tuple);
        }

        Object[][][] graph = transitions(states, widths);
        for (int i = 0; i < count; i++) initialize.invoke(states[i], graph[i]);
        return states;
    }

    // States differing only in one property share its transition row.
    static Object[][][] transitions(Object[] states, int[] widths) {
        int count = states.length;
        int dimensions = widths.length;
        Class<?> stateType = states.getClass().getComponentType();
        Object[][][] graph = (Object[][][]) Array.newInstance(states.getClass(), count, dimensions);
        int stride = 1;
        for (int p = dimensions - 1; p >= 0; p--) {
            int width = widths[p];
            int span = stride * width;
            for (int start = 0; start < count; start += span) {
                for (int offset = 0; offset < stride; offset++) {
                    Object[] row = (Object[]) Array.newInstance(stateType, width);
                    for (int k = 0; k < width; k++) {
                        int id = start + offset + k * stride;
                        row[k] = states[id];
                        graph[id][p] = row;
                    }
                }
            }
            stride = span;
        }
        return graph;
    }
}
