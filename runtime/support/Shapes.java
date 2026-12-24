package axial.runtime;

import java.util.ArrayList;

/** The block states whose shape this thread works out right now. */
public final class Shapes {
    private static final ThreadLocal<ArrayList<Object>> BUILDING = ThreadLocal.withInitial(ArrayList::new);

    private Shapes() {}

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
