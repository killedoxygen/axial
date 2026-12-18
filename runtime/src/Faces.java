package axial;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.List;

/** Temporary buckets for the six directions in QuadCollection.Builder. */
public final class Faces {
    private final List<?>[] buckets = new List<?>[6];
    private boolean empty = true;

    public static Faces create() {
        return new Faces();
    }

    public boolean isEmpty() {
        return empty;
    }

    public Collection<?> get(Object face) {
        List<?> bucket = buckets[((Enum<?>) face).ordinal()];
        return bucket == null ? Collections.emptyList() : bucket;
    }

    public boolean put(Object face, Object quad) {
        int index = ((Enum<?>) face).ordinal();
        @SuppressWarnings("unchecked")
        List<Object> bucket = (List<Object>) buckets[index];
        if (bucket == null) {
            bucket = new ArrayList<>(1);
            buckets[index] = bucket;
            empty = false;
        }
        return bucket.add(quad);
    }

    public boolean putAll(Object face, Iterable<?> quads) {
        boolean changed = false;
        for (Object quad : quads) changed |= put(face, quad);
        return changed;
    }
}
