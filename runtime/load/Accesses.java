package axial.load;

import java.lang.reflect.*;
import java.util.*;

/**
 * Forge and NeoForge read which members mods want to open at each start. The linked classes have that, so the files
 * only matter to some other class. This class joins the package of the list that they fill.
 */
final class Accesses {
    private static final Map<Object, List<Object[]>> files = new IdentityHashMap<>();
    private static volatile boolean waiting;

    private Accesses() {}

    /** Whether a file can wait. The list loads all of them in their order before anyone asks it something. */
    static boolean later(Object list, Object... file) {
        if (Found.about(Found.SAME) == null || Thread.holdsLock(files)) return false;
        synchronized (files) {
            files.computeIfAbsent(list, own -> new ArrayList<>()).add(file);
            waiting = true;
        }
        return true;
    }

    static void now(Object list) {
        if (!waiting || Thread.holdsLock(files)) return;
        synchronized (files) {
            List<Object[]> own = files.remove(list);
            waiting = !files.isEmpty();
            if (own != null) try {
                for (Method load : list.getClass().getMethods()) if (load.getName().equals("loadFromPath")) for (Object[] file : own) load.invoke(list, file);
            } catch (ReflectiveOperationException failure) {
                throw new IllegalStateException(failure);
            }
        }
    }
}
