package look;

import java.io.*;
import java.util.*;

/** Starts the game as before and observes it from its own threads. It sleeps until the driver puts a file there, because reading the input would hold up a loader that looks at its terminal. */
public final class Look {
    static final long began = System.nanoTime();
    static final Properties plan = new Properties();
    static String out;

    static int ms() { return (int) ((System.nanoTime() - began) / 1000000); }

    static synchronized void say(String text) { System.out.println("WATCH " + text + " @" + ms()); System.out.flush(); }

    public static void main(String[] a) throws Throwable {
        // The file with the plan, the entry point of the game and its arguments.
        String path = System.getProperty("java.class.path");
        System.setProperty("java.class.path", path.substring(0, path.lastIndexOf(File.pathSeparatorChar)));
        Thread observer = new Thread(() -> {
            try {
                try (InputStream in = new FileInputStream(a[0])) { plan.load(new InputStreamReader(in, "UTF-8")); }
                out = plan.getProperty("out");
                for (File go = new File(plan.getProperty("go")); !go.exists();) Thread.sleep(50);
                if (plan.getProperty("mode").equals("before")) { new Old().run(); say("done"); return; }
                G.read(plan.getProperty("names"));
                while (!G.find()) Thread.sleep(50);
                String mode = plan.getProperty("mode");
                if (mode.equals("speed")) new Speed().run();
                else if (mode.equals("prime")) new Prime().run();
                else new Digest().run();
            } catch (Throwable t) {
                StringWriter text = new StringWriter();
                t.printStackTrace(new PrintWriter(text));
                for (String line : text.toString().split("\r?\n")) say("trace " + line.trim());
                say("failed " + t);
            }
            say("done");
        }, "Look");
        observer.setDaemon(true);
        observer.start();
        if (Integer.getInteger("look.samples") != null) Samples.ready();
        if (Integer.getInteger("look.hold") != null) Hold.begin();
        Class.forName(a[1]).getMethod("main", String[].class).invoke(null, (Object) Arrays.copyOfRange(a, 2, a.length));
    }
}
