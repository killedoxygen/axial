package axial.runtime;

import java.lang.invoke.MethodHandle;
import com.mojang.text2speech.Narrator;

/** A disabled narrator needs no native engine. Availability checks still query the real device. */
public final class Speech implements Narrator {
    private Narrator engine;

    // The independently linked screen can load before the narrator. Publish an
    // unbound operation only, never the active client or its native engine.
    private static final class Mode {
        final MethodHandle read;
        final Object off;
        Mode(MethodHandle read, Object off) {
            this.read = read;
            this.off = off;
        }
    }
    private static volatile Mode mode;

    public static Narrator create(MethodHandle read, Object off) {
        mode = new Mode(read, off);
        return new Speech();
    }

    public static boolean automatic(Object narrator, MethodHandle active) throws Throwable {
        Mode current = mode;
        if (current != null && narrator.getClass() == current.read.type().parameterType(0)
                && current.read.invoke(narrator) == current.off) return false;
        return (boolean) active.invoke(narrator);
    }

    private synchronized Narrator engine() {
        if (engine == null) engine = Narrator.getNarrator();
        return engine;
    }

    public boolean active() { return engine().active(); }
    public void say(String text, boolean interrupt) { engine().say(text, interrupt); }
    public void say(String text, boolean interrupt, float volume) { engine().say(text, interrupt, volume); }
    public synchronized void clear() { if (engine != null) engine.clear(); }
    public synchronized void destroy() { if (engine != null) engine.destroy(); }
}
