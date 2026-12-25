import java.util.concurrent.atomic.*;
import java.util.concurrent.locks.LockSupport;

/** New classes run on every processor while one thread changes what Java may compile, as Axial does while a game loads. */
public class Force {
    static final class Loader extends ClassLoader {
        Loader() { super(Force.class.getClassLoader()); }
        Runnable work(byte[] bytes) throws Exception { return (Runnable) defineClass(null, bytes, 0, bytes.length).getConstructor().newInstance(); }
    }

    public static void main(String[] args) throws Exception {
        String how = args[0]; long seconds = Long.parseLong(args[1]), pause = Long.parseLong(args[2]);
        byte[] bytes = java.nio.file.Files.readAllBytes(java.nio.file.Paths.get(args[3], args[4] + ".class"));
        jdk.test.whitebox.WhiteBox vm = new jdk.test.whitebox.WhiteBox();
        vm.setBooleanVMFlag("DisplayVMOutput", true);
        AtomicLong classes = new AtomicLong(), changes = new AtomicLong();
        long end = System.nanoTime() + seconds * 1_000_000_000L;
        for (int t = 0; t < Runtime.getRuntime().availableProcessors(); t++) new Thread(() -> {
            Object[] kept = new Object[60];
            try {
                for (int i = 0; System.nanoTime() < end; i++) {
                    Runnable work = new Loader().work(bytes); kept[i % kept.length] = work;
                    for (int n = 0; n < 200; n++) work.run();
                    classes.incrementAndGet();
                }
            } catch (Throwable failure) { failure.printStackTrace(); System.exit(3); }
        }).start();
        String[] names = {"Tier4InvocationThreshold", "Tier4MinInvocationThreshold", "Tier4CompileThreshold", "Tier4BackEdgeThreshold"};
        long[] usual = {5000, 600, 15000, 40000};
        long said = 0;
        for (boolean held = true; System.nanoTime() < end; held = !held) {
            if (how.equals("level")) vm.setIntxVMFlag("TieredStopAtLevel", held ? 2 : 4);
            if (how.equals("thresholds")) for (int i = 0; i < 4; i++) vm.setIntxVMFlag(names[i], held ? Integer.MAX_VALUE : usual[i]);
            if (!how.equals("none")) changes.incrementAndGet();
            LockSupport.parkNanos(pause * 1000);
            if (System.nanoTime() - said > 200_000_000L) { said = System.nanoTime(); System.out.println("classes " + classes + " changes " + changes); System.out.flush(); }
        }
        System.out.println("done classes " + classes + " changes " + changes); System.out.flush();
        Thread.sleep(500); System.exit(0);
    }
}
