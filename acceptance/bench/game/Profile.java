package bench;

import java.nio.file.Path;
import jdk.jfr.consumer.*;

/** Stream only CPU stacks, sampled allocation weights and GC pauses. */
public final class Profile {
    public static void main(String[] args) throws Exception {
        try (var events = new RecordingFile(Path.of(args[0]))) {
            while (events.hasMoreEvents()) {
                var event = events.readEvent();
                var kind = event.getEventType().getName();
                long ms = event.getStartTime().toEpochMilli();
                if (kind.equals("jdk.GarbageCollection")) {
                    System.out.println(ms + "\tgc\t" + event.getDuration("sumOfPauses").toNanos());
                    continue;
                }
                boolean cpu = kind.equals("jdk.ExecutionSample");
                if (!cpu && !kind.equals("jdk.ObjectAllocationSample")) continue;
                var thread = cpu ? event.getThread("sampledThread") : event.getThread();
                var stack = event.getStackTrace();
                if (thread == null || stack == null) continue;
                var row = new StringBuilder().append(ms).append(cpu ? "\tcpu\t" : "\talloc\t")
                    .append(cpu ? 1 : event.getLong("weight")).append('\t').append(thread.getJavaName());
                for (var frame : stack.getFrames()) {
                    if (frame.isJavaFrame()) row.append('\t').append(frame.getMethod().getType().getName()).append('#').append(frame.getMethod().getName());
                }
                System.out.println(row);
            }
        }
    }
}
