package axial.runtime;

/**
 * The sound system of the game. Each reload starts a new one on a thread of its own, unless one is there. One that is
 * still starting didn't count, and the second then failed on the open device and left the game silent.
 */
public final class Sounds {
    /** As long as a device that answers can need. After that, the game goes on as it always did. */
    private static final int PATIENCE = 5000;
    private static Thread starting;

    /** The game asks next whether a sound system is there. */
    public static synchronized void settle() {
        if (starting == null) return;
        try {
            starting.join(PATIENCE);
        } catch (InterruptedException stopped) {
            Thread.currentThread().interrupt();
        }
    }

    public static synchronized void start(Thread system) {
        starting = system;
        system.start();
    }
}
