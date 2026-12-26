package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;

/** Which block states work out their shape late, those for which this thread does it right now, and what their sides have in common. */
public final class Shapes {
    private static final Map<Class<?>, Boolean> WAITS = new ConcurrentHashMap<>();
    private static final ThreadLocal<ArrayList<Object>> BUILDING = ThreadLocal.withInitial(ArrayList::new);

    private static final int SIDES = 1 << 16;

    /** The answers for one of the two shapes that every side is compared with. */
    static final class Compared {
        private final Object how;
        private final Map<Object, Boolean> sides = new IdentityHashMap<>();

        private Compared(Object how) { this.how = how; }
    }

    private Shapes() {}

    /** Shapes never change, so the answer for the same two holds. */
    public static boolean compare(Object side, Object with, Object how, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null) return (boolean) original.invoke(side, with, how);
        Boolean known = null;
        Compared compared;
        synchronized (reload.compared) {
            compared = reload.compared.computeIfAbsent(with, any -> new Compared(how));
            if (compared.how == how) known = compared.sides.get(side);
        }
        if (known != null) return known;
        boolean answer = (boolean) original.invoke(side, with, how);
        if (compared.how == how) synchronized (reload.compared) { if (compared.sides.size() < SIDES) compared.sides.put(side, answer); }
        return answer;
    }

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
