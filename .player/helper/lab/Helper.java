package lab;

import java.io.File;
import java.util.List;

/** For the lab only: starts a harmless program that waits, or prints without end, if the game folder asks for it. */
public class Helper implements net.fabricmc.api.ClientModInitializer {
    public void onInitializeClient() {
        boolean windows = System.getProperty("os.name").startsWith("Win");
        if (new File("child.txt").exists()) {
            try {
                new ProcessBuilder(windows ? List.of("ping", "-n", "1500", "127.0.0.1") : List.of("sleep", "1500"))
                    .redirectOutput(ProcessBuilder.Redirect.DISCARD).start();
            } catch (java.io.IOException error) {
                System.out.println("The helper program did not start");
            }
        }
        if (new File("noisy.txt").exists()) {
            Thread thread = new Thread(() -> {
                try {
                    for (long line = 0; ; Thread.sleep(100)) {
                        for (int i = 0; i < 200; i++) System.out.println("noise " + line++ + " from a mod that prints what it does all the time");
                    }
                } catch (InterruptedException stopped) { }
            }, "noise");
            thread.setDaemon(true);
            thread.start();
        }
    }
}
