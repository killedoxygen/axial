package axial;

import java.lang.invoke.MethodHandle;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Iterator;
import java.util.List;
import org.objectweb.asm.Handle;
import static org.objectweb.asm.Opcodes.H_INVOKEVIRTUAL;

/** Bind the provider list in FontManager.finalizeProviderLoading. */
public final class Fonts {
    private static final byte[] DIGITS = new byte[256];
    static {
        Arrays.fill(DIGITS, (byte) -1);
        for (byte i = 0; i < 16; i++) DIGITS["0123456789ABCDEF".charAt(i)] = i;
    }

    public static int digit(byte value) {
        return DIGITS[value & 255];
    }

    final String descriptor;
    final Handle unwrap;
    private final List<String> eager = new ArrayList<>();

    Fonts(String[] names, boolean named) {
        String provider = names[1], conditional = names[2];
        boolean direct = conditional.equals("-");
        descriptor = "(Ljava/util/List;L" + (direct ? provider : conditional) + ";)V";
        unwrap = direct ? null : new Handle(H_INVOKEVIRTUAL, conditional,
            named ? "provider" : "a", "()L" + provider + ";", false);
        for (int i = 3; i < names.length; i++) eager.add(names[i].replace('/', '.'));
    }

    public static Iterator<?> warmup(List<?> entries, MethodHandle unwrap) throws Throwable {
        return Bridge.game.fonts.needsWarmup(entries, unwrap) ? entries.iterator() : Collections.emptyIterator();
    }

    // The warmup discards every glyph. Only skip it if every lookup is a pure
    // read. A single lazy provider needs the original search order for all glyphs.
    boolean needsWarmup(List<?> entries, MethodHandle unwrap) throws Throwable {
        for (Object entry : entries) {
            Object provider = unwrap == null ? entry : unwrap.invoke(entry);
            Class<?> type = provider.getClass();
            if (type.getClassLoader() != Fonts.class.getClassLoader() || !eager.contains(type.getName())) return true;
        }
        return false;
    }
}
