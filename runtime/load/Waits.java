package axial.load;

import java.util.concurrent.*;

/** The first thread shows progress while another one prepares the game. */
public final class Waits {
    private Waits() {}

    /** Sleeps no longer than the work takes. Whoever waits asks for its result afterwards. */
    public static void sleep(long millis, Future<?> work) throws InterruptedException {
        try {
            work.get(millis, TimeUnit.MILLISECONDS);
        } catch (TimeoutException | ExecutionException | CancellationException finished) { /* The loop around this asks again. */ }
    }
}
