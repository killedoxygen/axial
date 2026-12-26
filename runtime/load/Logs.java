package axial.load;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.lang.module.ModuleReader;
import java.net.URI;
import java.util.concurrent.FutureTask;

/** The loader sets its log up again just before the game starts. Another thread reads the settings for that ahead. */
public final class Logs {
    private static FutureTask<Object[]> ahead;

    private Logs() {}

    /** The handles are the steps of the loader, which looks for this file in its own module. */
    public static void ahead(Class<?> loader, String file, MethodHandle factory, MethodHandle context, MethodHandle source, MethodHandle read) {
        ahead = Threads.start("Prepare log", () -> {
            URI place;
            try (ModuleReader files = loader.getModule().getLayer().configuration().findModule(loader.getModule().getName()).get().reference().open()) {
                place = files.find(file).get();
            }
            try {
                Object log = context.invoke(), settings = source.invoke(place);
                return new Object[] {log, settings, read.invoke(factory.invoke(), log, settings)};
            } catch (Throwable failure) {
                throw new IOException(failure);
            }
        });
    }

    /** The settings for this log from this source. */
    public static Object read(Object factory, Object log, Object source, MethodHandle stream, MethodHandle read) throws Throwable {
        FutureTask<Object[]> task = ahead;
        ahead = null;
        Threads.join(task);
        Object[] known = null;
        try {
            if (task != null) known = task.get();
        } catch (Exception unread) { /* Then the loader reads them and meets the same trouble. */ }
        if (known == null || known[0] != log || !known[1].toString().equals(source.toString())) return read.invoke(factory, log, source);
        ((InputStream) stream.invoke(source)).close();
        return known[2];
    }
}
