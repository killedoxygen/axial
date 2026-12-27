package axial.watch;

import java.lang.reflect.Method;

/** Ends a run whose main thread failed before the loader was linked. Threads that a loader left behind would keep it alive. */
final class End extends Thread {
    private final Thread main = Thread.currentThread();

    End() {
        super("axial");
        setDaemon(true);
    }

    @Override public void run() {
        try {
            main.join();
            // A loader can forbid an ordinary exit.
            Method halt = Class.forName("java.lang.Shutdown").getDeclaredMethod("halt0", int.class);
            halt.setAccessible(true);
            halt.invoke(null, 1);
        } catch (InterruptedException | ReflectiveOperationException impossible) {
            throw new IllegalStateException(impossible);
        }
    }
}
