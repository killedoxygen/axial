package axial.load;

import java.nio.ByteBuffer;
import java.nio.file.Path;

/** The module that each archive of the class path is. A loader opens all of them once only to learn it. */
public final class Names {
    private Names() {}

    /** Without the version in its folder, the file alone can give another name. */
    static String question(Path archive) {
        int parts = archive.getNameCount();
        return "module " + archive.subpath(Math.max(0, parts - 3), parts).toString().replace('\\', '/');
    }

    /** Null for an archive that nobody asked before. */
    public static String of(Path archive) {
        ByteBuffer known = Found.about(question(archive));
        return known == null ? null : Found.text(known);
    }
}
