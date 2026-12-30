package axial.load;

import com.sun.management.OperatingSystemMXBean;
import java.lang.management.ManagementFactory;

/**
 * How busy the game keeps the processor. For the first answer Java 21 sets up the counters of Windows, which takes a
 * core for almost half a second while the game loads. The time that the process used says the same.
 */
public final class Usage {
    private static long used, asked = System.nanoTime() - ManagementFactory.getRuntimeMXBean().getUptime() * 1_000_000;

    private Usage() {}

    /** The share of all processors since the last question. */
    public static synchronized double of(OperatingSystemMXBean system) {
        long time = system.getProcessCpuTime(), now = System.nanoTime();
        if (time < 0) return system.getProcessCpuLoad();
        double share = (double) (time - used) / Math.max(1, now - asked) / system.getAvailableProcessors();
        used = time;
        asked = now;
        return Math.min(1, share);
    }
}
