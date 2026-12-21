package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.Locale;

/** Requests that the window system of one platform does not know. */
public final class Window {
    /** A window on macOS shows the icon of its application. Newer libraries report the request as an error. */
    public static void icon(long window, Object images, MethodHandle original) throws Throwable {
        if (!System.getProperty("os.name", "").toLowerCase(Locale.ROOT).contains("mac")) original.invoke(window, images);
    }
}
