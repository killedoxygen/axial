package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.nio.ByteBuffer;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.FutureTask;

/** Open the default sound device while resources load. The original caller still receives the result. */
public final class Audio {
    private static FutureTask<Long> device;
    private static boolean prepared;

    public static synchronized void prepare(MethodHandle open) {
        if (prepared || Runtime.getRuntime().availableProcessors() < 2) return;
        prepared = true;
        FutureTask<Long> task = new FutureTask<>(() -> {
            try {
                return (long) open.invokeExact((ByteBuffer) null);
            } catch (Exception | Error failure) {
                throw failure;
            } catch (Throwable failure) {
                throw new AssertionError(failure);
            }
        });
        Thread worker = new Thread(task, "Prepare sound device");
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
        return task;
    }

    /** Only the first request can use the prepared device. Retries and reloads open their own. */
    public static long open(ByteBuffer name, MethodHandle original) throws Throwable {
        FutureTask<Long> task = take();
        if (task == null) return (long) original.invokeExact(name);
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
