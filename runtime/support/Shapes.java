package axial.runtime;

import java.util.ArrayList;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/** Which block states work out their shape late, and those for which this thread does it right now. */
public final class Shapes {
    private static final Map<Class<?>, Boolean> WAITS = new ConcurrentHashMap<>();
    private static final ThreadLocal<ArrayList<Object>> BUILDING = ThreadLocal.withInitial(ArrayList::new);

    private Shapes() {}

    public static boolean waits(Object block, String names) {
        return WAITS.computeIfAbsent(block.getClass(), type -> names.contains(" " + type.getName() + " "));
    }

    public static boolean enter(Object state) {
        ArrayList<Object> building = BUILDING.get();
        for (Object other : building) if (other == state) return false;
        building.add(state);
        return true;
    }

    public static void leave() {
        ArrayList<Object> building = BUILDING.get();
        building.remove(building.size() - 1);
    }
}
