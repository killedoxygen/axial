package look;

import java.time.Duration;

/**
 * What every thread runs during the flight, by Java's own recorder. Unlike a plain stack it says of each frame whether
 * that is compiled code of its own, built into the code of its caller, or not compiled. This code still compiles for Java 8.
 */
final class Samples {
    private static Object recording;

    /** The first recording changes classes of Java itself, and Java then drops all code that it has compiled. Before the game there is none to lose. */
    static void ready() {
        try {
            begin(1000);
            call("stop");
            call("close");
        } catch (Throwable t) { Look.say("samples failed " + t); }
    }

    static void begin(int ms) throws Exception {
        Class<?> type = Class.forName("jdk.jfr.Recording"), settings = Class.forName("jdk.jfr.EventSettings");
        recording = type.getConstructor().newInstance();
        Object event = type.getMethod("enable", String.class).invoke(recording, "jdk.ExecutionSample");
        settings.getMethod("withStackTrace").invoke(event);
        settings.getMethod("withPeriod", Duration.class).invoke(event, Duration.ofMillis(ms));
        call("start");
    }

    static void call(String what) throws Exception { recording.getClass().getMethod(what).invoke(recording); }

    static void write(String file) throws Exception {
        recording.getClass().getMethod("dump", java.nio.file.Path.class).invoke(recording, java.nio.file.Paths.get(file));
        call("close");
    }
}
