package schema;

import axial.runtime.Unicode;
import java.io.*;

interface Picture {}
class Narrow implements Picture { Narrow(byte[] rows) {} }
class Wide implements Picture { Wide(short[] rows) {} }
class Broad implements Picture { Broad(int[] rows, int width) {} }
interface Reader { void accept(int character, Picture rows); }

abstract class Unihex {
    /** The file for the game's own way to read it, or null when everything arrived. */
    private static InputStream axial$unicode(InputStream file, Reader to) throws IOException {
        var font = new Unicode(file);
        if (!font.read()) return font.again();
        for (int i = 0; i < font.count; i++) {
            var rows = font.rows[i];
            to.accept(font.characters[i], rows instanceof byte[] narrow ? new Narrow(narrow) : rows instanceof short[] wide ? new Wide(wide) : new Broad((int[]) rows, font.widths[i]));
        }
        return null;
    }
}
