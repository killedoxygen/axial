package axial.load;

import java.nio.ByteBuffer;

/**
 * Loads the classes that the game is about to use on other threads, in the order in which it and the mods reach them. The table
 * serves each one as the loader would. None is initialized here, so the game keeps its own order.
 */
final class Ahead {
    /** What loads the game, once the loader is about to enter it. */
    static volatile ClassLoader game;
    private static boolean started;

    private Ahead() {}

    static synchronized void start() {
        ClassLoader loader = game;
        if (started || loader == null || Runtime.getRuntime().availableProcessors() < 4) return;
        started = true;
        for (String part : new String[]{"order", "order of mods"}) {
            ByteBuffer order = Found.about(part);
            if (order != null) try {
                Thread worker = new Thread(() -> load(order, loader), "Prepare startup classes");
                worker.setDaemon(true);
                worker.start();
            } catch (SecurityException | OutOfMemoryError unavailable) { /* Everything loads on demand. */ }
        }
    }

    private static void load(ByteBuffer order, ClassLoader loader) {
        for (String name : Found.text(order).split("\n")) if (Table.serves(name)) try {
            Class.forName(name, false, loader).getDeclaredConstructors();
        } catch (ClassNotFoundException | LinkageError unavailable) { /* The game asks again and gets the error. */ }
    }
}
