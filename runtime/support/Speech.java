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

        boolean off(Object narrator) throws Throwable {
            return (read.type().parameterCount() == 0 ? read.invoke() : read.invoke(narrator)) == off;
        }
    }
    private static volatile Mode mode;

    public static Narrator create() { return new Speech(); }

    public static Narrator create(MethodHandle read, Object off) {
        mode = new Mode(read, off);
        return new Speech();
    }

    // The caller proved that it does nothing with an available device while the setting is off.
    public static boolean query(Narrator voice, Object setting, Object off) {
        return setting != off && voice.active();
    }

    public static boolean automatic(Object narrator, MethodHandle active) throws Throwable {
        Mode current = mode;
        if (current != null && narrator.getClass() == active.type().parameterType(0) && current.off(narrator)) return false;
        return (boolean) active.invoke(narrator);
    }

    private synchronized Narrator engine() {
        if (engine == null) engine = Narrator.getNarrator();
        return engine;
    }

    public boolean active() { return engine().active(); }
    public void say(String text) { engine().say(text); }
    public void say(String text, boolean interrupt) { engine().say(text, interrupt); }
    public void say(String text, boolean interrupt, float volume) { engine().say(text, interrupt, volume); }
    public synchronized void clear() { if (engine != null) engine.clear(); }
    public synchronized void destroy() { if (engine != null) engine.destroy(); }
}
