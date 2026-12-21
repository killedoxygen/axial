package axial.runtime;

/** The initial splash owns a single successful transition on the render thread. */
public final class Presentation {
    private static boolean finished;
    private static long titleUntil;

    public static boolean complete(boolean fadeIn) {
        if (finished || fadeIn) return false;
        finished = true;
        titleUntil = System.nanoTime() + 2_000_000_000L;
        Fixers.resume();
        return true;
    }

    public static float exit(boolean initial) {
        return initial ? 100f : 1000f;
    }

    public static float title(float normal) {
        return finished && System.nanoTime() - titleUntil < 0 ? normal / 10f : normal;
    }
}
