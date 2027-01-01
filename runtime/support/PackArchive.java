package axial.runtime;

import java.io.*;
import java.lang.ref.SoftReference;
import java.util.*;
import java.util.zip.*;

/**
 * Two indexes for one open archive. ZipFile still decodes, handles duplicate names and answers
 * every hit.
 */
public final class PackArchive extends ZipFile {
    private static final int MASK = (1 << 17) - 1;
    private BitSet names;
    private int lookups, scans;
    private SoftReference<List<ZipEntry>> listing;

    public PackArchive(File file) throws IOException {
        super(file);
    }

    @Override public synchronized ZipEntry getEntry(String name) {
        // Previews open a pack only for its metadata, so the index waits for more
        // lookups.
        if (++lookups == 64 && size() <= 16384) names = index();
        if (names != null && name != null && !names.get(name.hashCode() & MASK)) {
            for (int i = 0; i < name.length(); i++)
                if (name.charAt(i) == 0 || name.charAt(i) >= 128) return super.getEntry(name);
            return null;
        }
        return super.getEntry(name);
    }

    // Reloads list an archive once for each kind of resource. The memory can be reclaimed
    // afterwards.
    @Override public synchronized Enumeration<? extends ZipEntry> entries() {
        List<ZipEntry> known = listing == null ? null : listing.get();
        if (known == null && ++scans > 1 && scans <= 4) {
            known = list();
            if (known == null) scans = 4;
            else listing = new SoftReference<>(known);
        }
        return known == null ? super.entries() : Collections.enumeration(known);
    }

    private List<ZipEntry> list() {
        int count = size(), budget = 2 << 20;
        if (count > 32768) return null;
        List<ZipEntry> entries = new ArrayList<>(count);
        for (Enumeration<? extends ZipEntry> files = super.entries(); files.hasMoreElements();) {
            ZipEntry entry = files.nextElement();
            byte[] extra = entry.getExtra();
            budget -= entry.getName().length() + (extra == null ? 0 : extra.length);
            if (budget < 0 || entry.getComment() != null) return null;
            entries.add(entry);
        }
        return entries;
    }

    private BitSet index() {
        BitSet bits = new BitSet(MASK + 1);
        int budget = 1 << 20;
        try {
            Enumeration<? extends ZipEntry> files = super.entries();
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
        listing = null;
        super.close();
    }
}
