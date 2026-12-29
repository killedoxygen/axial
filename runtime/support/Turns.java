package axial.runtime;

import java.util.*;
import java.util.concurrent.*;
import java.util.function.Supplier;

/**
 * Searches that the game hands to its helper threads all at once, long before it needs what they find. They would keep
 * every thread from loading the land around the player. Here each thread goes on with other work after every search.
 */
public final class Turns {
    private static final Turns ALL = new Turns();
    private final Deque<Runnable> waiting = new ArrayDeque<>();
    private int threads;

    /** Later leads to the same threads. It never keeps the next search on the thread that asks. */
    public static <T> CompletableFuture<T> supply(Supplier<T> search, Executor threads, Executor later) {
        CompletableFuture<Void> turn = new CompletableFuture<>();
        CompletableFuture<T> found = turn.thenApply(start -> search.get());
        ALL.add(() -> turn.complete(null), threads, later);
        return found;
    }

    private void add(Runnable search, Executor executor, Executor later) {
        synchronized (this) {
            waiting.add(search);
            if (threads >= Math.max(1, Runtime.getRuntime().availableProcessors() - 1)) return;
            threads++;
        }
        executor.execute(() -> next(later));
    }

    private void next(Executor later) {
        Runnable search;
        synchronized (this) {
            search = waiting.poll();
            if (search == null) threads--;
        }
        if (search == null) return;
        search.run();
        later.execute(() -> next(later));
    }
}
