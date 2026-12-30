package axial.load;

import java.nio.ByteBuffer;

/**
 * Loads the classes that the game is about to use on other threads, in the order in which it and the mods reach them. The table
 * serves each one as the loader would. None is initialized here, so the game keeps its own order.
 */
final class Ahead {
    /** What loads the game, once the loader is about to enter it. */
    static volatile ClassLoader game;
    private static final ThreadLocal<Boolean> here = new ThreadLocal<>();
    private static boolean started;

    private Ahead() {}

    static synchronized void start() {
        ClassLoader loader = game;
        if (started || loader == null || Runtime.getRuntime().availableProcessors() < 4) return;
        started = true;
        for (String part : new String[]{"order", "order of mods"}) {
            ByteBuffer order = Found.about(part);
            if (order != null) try {
                Threads.start("Prepare startup classes", () -> load(order, loader));
            } catch (OutOfMemoryError unavailable) { /* Everything loads on demand. */ }
        }
    }

    /**
     * Whether this thread only loads ahead. Mods run code where a class takes the loader's own path, and only the game
     * decides when. A linked class can need such a one for its superclass, a parameter or its verification. This then
     * ends with an error, which nobody keeps, and the game asks for both again. If the loader were told that there is
     * no such class, it could take the unchanged one from its parent.
     */
    static boolean leaves(boolean exists) {
        if (!here()) return false;
        if (exists) throw new NoClassDefFoundError();
        return true;
    }

    static boolean here() { return here.get() != null; }

    private static Void load(ByteBuffer order, ClassLoader loader) {
        here.set(true);
        for (String name : Found.text(order).split("\n")) if (Table.serves(name)) try {
            Class.forName(name, false, loader).getDeclaredConstructors();
        } catch (ClassNotFoundException | LinkageError unavailable) { /* The game asks again. */ }
        here.remove();
        return null;
    }
}
