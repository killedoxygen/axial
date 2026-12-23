package axial.watch;

import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Stands in for random identifiers while a loader is linked. Mixin puts them into the names of classes, methods and
 * fields, and equal launches must have equal classes.
 */
public final class Sequence {
    private static final Map<String, AtomicLong> callers = new ConcurrentHashMap<>();

    private Sequence() {}

    /** Each caller has a sequence of its own, so none depends on what other threads do. */
    public static UUID next() {
        // This method, then the one of the platform that asked for it.
        String caller = new Throwable().getStackTrace()[2].getClassName();
        AtomicLong count = new AtomicLong(), known = callers.putIfAbsent(caller, count);
        long number = (known == null ? count : known).getAndIncrement();
        UUID name = UUID.nameUUIDFromBytes((caller + ' ' + number).getBytes(StandardCharsets.UTF_8));
        return new UUID(name.getMostSignificantBits() & ~0xf000L | 0x4000L, name.getLeastSignificantBits());
    }
}
