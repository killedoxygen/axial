package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.nio.ByteBuffer;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

/** Open the default sound device while resources load. The original caller still receives the result. */
public final class Audio {
    private static final long UNUSED = TimeUnit.MINUTES.toNanos(1);
    private static FutureTask<Long> device;
    private static MethodHandle close;
    private static String chosen;
    private static boolean prepared;

    /** Every request without a name selects the same device. */
    public static void prepare(MethodHandle open, MethodHandle close) {
        prepare(() -> (long) open.invokeExact((ByteBuffer) null), null, close);
    }

    /** The name of the default device, as the game reads it. A later request can still name another. */
    public static void prepare(String name, MethodHandle open, MethodHandle close) {
        if (name != null) prepare(() -> (long) open.invokeExact((CharSequence) name), name, close);
    }

    private interface Opening { long open() throws Throwable; }

    private static synchronized void prepare(Opening opening, String name, MethodHandle closing) {
        if (prepared || Runtime.getRuntime().availableProcessors() < 2) return;
        prepared = true;
        chosen = name;
        close = closing;
        FutureTask<Long> task = new FutureTask<>(() -> {
            try {
                return opening.open();
            } catch (Exception | Error failure) {
                throw failure;
            } catch (Throwable failure) {
                throw new AssertionError(failure);
            }
        });
        Thread worker = new Thread(() -> {
            task.run();
            expire(UNUSED);
        }, "Prepare sound device");
        worker.setDaemon(true);
        try {
            worker.start();
            device = task;
        } catch (OutOfMemoryError unavailable) {
            // The original call opens the device instead.
        }
    }

    private static synchronized FutureTask<Long> take() {
        FutureTask<Long> task = device;
        device = null;
        Audio.class.notifyAll();
        return task;
    }

    /** The request can live in another class, which a mod can change. A device that nobody takes closes again. */
    static void expire(long patience) {
        long end = System.nanoTime() + patience;
        synchronized (Audio.class) {
            try {
                for (long left; device != null && (left = end - System.nanoTime()) > 0;) TimeUnit.NANOSECONDS.timedWait(Audio.class, left);
            } catch (InterruptedException stopped) { /* Nobody else knows this thread. */ }
        }
        discard(take());
    }

    private static void discard(FutureTask<Long> task) {
        try {
            long unwanted = task == null ? 0 : result(task);
            if (unwanted != 0) { boolean closed = (boolean) close.invokeExact(unwanted); }
        } catch (Throwable failed) { /* Nothing opened, or the library has already reported it. */ }
    }

    /** Only the first request can use the prepared device. Retries and reloads open their own. */
    public static long open(ByteBuffer name, MethodHandle original) throws Throwable {
        FutureTask<Long> task = take();
        return task == null ? (long) original.invokeExact(name) : result(task);
    }

    /** A request for another device closes the prepared one first. */
    public static long open(CharSequence name, MethodHandle original) throws Throwable {
        FutureTask<Long> task = take();
        if (task != null && name != null && chosen.contentEquals(name)) return result(task);
        discard(task);
        return (long) original.invokeExact(name);
    }

    private static long result(FutureTask<Long> task) throws Throwable {
        boolean interrupted = false;
        try {
            while (true) {
                try {
                    return task.get();
                } catch (InterruptedException retry) {
                    interrupted = true;
                } catch (ExecutionException failed) {
                    throw failed.getCause();
                }
            }
        } finally {
            if (interrupted) Thread.currentThread().interrupt();
        }
    }
}
