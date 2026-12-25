package axial.load;

import java.util.concurrent.*;

/**
 * Work beside the first thread. LWJGL brings Windows down when any thread at all ends just as its native part has loaded,
 * and that part takes long to load on the first start. So a thread without work stays until long after the game has loaded.
 */
public final class Threads {
    private static final Executor threads = new ThreadPoolExecutor(0, Integer.MAX_VALUE, 10, TimeUnit.MINUTES, new SynchronousQueue<>(), work -> {
        Thread thread = new Thread(work);
        thread.setDaemon(true);
        return thread;
    });

    private Threads() {}

    /** Fails with an OutOfMemoryError when there is no room for another thread. */
    public static <T> FutureTask<T> start(String name, Callable<T> work) {
        FutureTask<T> task = new FutureTask<>(work);
        ClassLoader context = Thread.currentThread().getContextClassLoader();
        threads.execute(() -> {
            Thread.currentThread().setName(name);
            Thread.currentThread().setContextClassLoader(context);
            task.run();
        });
        return task;
    }

    /** Waits for the end of this work, however it ends. */
    public static void join(FutureTask<?> task) {
        boolean interrupted = false;
        while (task != null) {
            try {
                task.get();
                break;
            } catch (InterruptedException retry) {
                interrupted = true;
            } catch (ExecutionException failed) {
                break;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }
}
