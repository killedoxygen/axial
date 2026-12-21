package axial.runtime;

import java.io.*;
import java.util.*;
import java.util.zip.*;

/** A bounded negative index. ZipFile still owns decoding, duplicate names and every hit. */
public final class PackArchive extends ZipFile {
    private static final int MASK = (1 << 17) - 1;
    private BitSet names;
    private int lookups;

    public PackArchive(File file) throws IOException {
        super(file);
    }

    @Override public synchronized ZipEntry getEntry(String name) {
        // Preview reads open the pack only for metadata. Avoid scanning those archives.
        if (++lookups == 64 && size() <= 16384) names = index();
        if (names != null && name != null && !names.get(name.hashCode() & MASK)) {
            for (int i = 0; i < name.length(); i++)
                if (name.charAt(i) == 0 || name.charAt(i) >= 128) return super.getEntry(name);
            return null;
        }
        return super.getEntry(name);
    }

    private BitSet index() {
        BitSet bits = new BitSet(MASK + 1);
        int budget = 1 << 20;
        try {
            Enumeration<? extends ZipEntry> files = entries();
            while (files.hasMoreElements()) {
                String name = files.nextElement().getName();
                if ((budget -= name.length()) < 0) return null;
                bits.set(name.hashCode() & MASK);
                if (name.endsWith("/")) bits.set(name.substring(0, name.length() - 1).hashCode() & MASK);
            }
            return bits;
        } catch (IllegalArgumentException | ZipError malformed) {
            return null;
        }
    }

    @Override public synchronized void close() throws IOException {
        names = null;
        super.close();
    }
}
