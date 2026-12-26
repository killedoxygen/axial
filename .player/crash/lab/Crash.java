package lab;

import java.lang.management.ManagementFactory;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;

/**
 * For the lab only. Writes down every start, and ends the start in the way that a file in the home
 * folder asks for: "native 1" crashes one start for real, "native 2" the next two.
 */
public class Crash {
    static void run() {
        try {
            Path home = Path.of(System.getProperty("user.home")), order = home.resolve("lab-crash.txt");
            boolean own = Path.of("").toAbsolutePath().toString().replace('\\', '/').contains("/instances/");
            boolean prepared = ManagementFactory.getRuntimeMXBean().getInputArguments().stream().anyMatch(it -> it.startsWith("-Daxial.") || it.startsWith("-XX:SharedArchiveFile"));
            String[] what = Files.exists(order) ? Files.readString(order).trim().split(" ") : new String[] {"none", "0"};
            int left = Integer.parseInt(what[1]);
            boolean acts = own && left > 0 && (prepared || !what[0].startsWith("prepared-"));
            Files.write(home.resolve("lab-starts.txt"), (System.currentTimeMillis() + " " + ProcessHandle.current().pid()
                + (own ? " game" : " rehearsal") + (prepared ? " prepared" : " normal") + " " + (acts ? what[0] : "goes-on") + "\n")
                .getBytes(StandardCharsets.UTF_8), StandardOpenOption.CREATE, StandardOpenOption.APPEND);
            if (!acts) return;
            Files.writeString(order, what[0] + " " + (left - 1));
            switch (what[0]) {
                case "native" -> {
                    var field = Class.forName("sun.misc.Unsafe").getDeclaredField("theUnsafe");
                    field.setAccessible(true);
                    Object memory = field.get(null);
                    memory.getClass().getMethod("putAddress", long.class, long.class).invoke(memory, 0L, 1L);
                }
                case "throw", "prepared-throw" -> throw new IllegalStateException("The lab's mod fails on purpose");
                case "exit" -> System.exit(1);
                case "halt" -> Runtime.getRuntime().halt(1);
                case "wait" -> Thread.sleep(40_000);
                default -> { }
            }
        } catch (java.io.IOException | ReflectiveOperationException | InterruptedException error) {
            System.out.println("The lab's mod could not do what it was asked: " + error);
        }
    }
}
