import java.io.*;
import java.nio.file.Path;
import java.util.*;
import java.util.zip.GZIPOutputStream;
import jdk.jfr.consumer.*;

/**
 * Frames.java <recording> <output>: every different stack of a recording and how often it was seen. A line "m <number> <method>" for each method,
 * a line "s <thread> <times> <frames>" for each stack, the running method first. The letter before the number of a method: J compiled code of its own,
 * I built into the next frame, P interpreted, N native.
 */
public class Frames {
    public static void main(String[] a) throws Exception {
        Map<String, Integer> methods = new LinkedHashMap<>();
        Map<String, Integer> stacks = new TreeMap<>();
        try (RecordingFile file = new RecordingFile(Path.of(a[0]))) {
            while (file.hasMoreEvents()) {
                RecordedEvent event = file.readEvent();
                if (!event.getEventType().getName().equals("jdk.ExecutionSample") || event.getStackTrace() == null) continue;
                RecordedThread thread = event.getThread("sampledThread");
                String name = thread == null || thread.getJavaName() == null ? "?" : thread.getJavaName().replaceAll("[-# ]?\\d+$", "").replace(' ', '_');
                StringBuilder key = new StringBuilder("s " + name + "\t");
                for (RecordedFrame frame : event.getStackTrace().getFrames()) {
                    String type = frame.getType(), method = frame.getMethod().getType().getName() + "." + frame.getMethod().getName();
                    char how = type.startsWith("JIT") ? 'J' : type.startsWith("Inl") ? 'I' : type.startsWith("Int") ? 'P' : 'N';
                    Integer number = methods.putIfAbsent(method, methods.size());
                    key.append(how).append(number == null ? methods.size() - 1 : number).append(' ');
                }
                stacks.merge(key.toString().trim(), 1, Integer::sum);
            }
        }
        try (PrintWriter to = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(a[1])), "UTF-8"))) {
            methods.forEach((method, number) -> to.println("m " + number + " " + method));
            stacks.forEach((key, times) -> to.println(key.replaceFirst("\t", " " + times + " ")));
        }
    }
}
