package look;

import java.io.*;
import java.lang.management.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

/**
 * About once a second of the flight: what the land helpers, the server and the drawing thread do. Java calls a thread
 * that runs and one that only waits for a processor both RUNNABLE; the processor time between two rows tells them apart.
 */
final class States {
    private static final ThreadMXBean threads = ManagementFactory.getThreadMXBean();

    static void record(long ms, int each) {
        try (PrintWriter to = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(Look.out + ".states.gz")), "UTF-8"))) {
            // Every stack is written once and has a number from then on.
            Map<String, Integer> stacks = new HashMap<>();
            long[] ids = {};
            long end = System.currentTimeMillis() + ms;
            for (int round = 0; System.currentTimeMillis() < end; round++) {
                if (round % 10 == 0) ids = ids();
                int at = Look.ms();
                for (ThreadInfo info : threads.getThreadInfo(ids, 60)) {
                    if (info == null) continue;
                    StringBuilder text = new StringBuilder();
                    for (StackTraceElement frame : info.getStackTrace()) text.append(text.length() == 0 ? "" : ";").append(frame.getClassName()).append('.').append(frame.getMethodName()).append(':').append(frame.getLineNumber());
                    String stack = plain(text.toString());
                    Integer number = stacks.get(stack);
                    if (number == null) {
                        stacks.put(stack, number = stacks.size());
                        to.println("{\"stack\":" + number + ",\"frames\":\"" + stack + "\"}");
                    }
                    to.println("{\"at\":" + at + ",\"thread\":\"" + plain(info.getThreadName()) + "\",\"state\":\"" + info.getThreadState() + "\",\"native\":" + info.isInNative()
                        + ",\"cpu\":" + threads.getThreadCpuTime(info.getThreadId()) / 1000 + ",\"blocked\":" + info.getBlockedCount() + ",\"waited\":" + info.getWaitedCount()
                        + ",\"lock\":\"" + plain(String.valueOf(info.getLockName())) + "\",\"owner\":\"" + plain(String.valueOf(info.getLockOwnerName())) + "\",\"in\":" + number + "}");
                }
                Thread.sleep(each);
            }
        } catch (Throwable t) { Look.say("states failed " + t); }
    }

    private static long[] ids() {
        List<Long> ids = new ArrayList<>();
        for (ThreadInfo info : threads.getThreadInfo(threads.getAllThreadIds())) {
            if (info == null) continue;
            String name = info.getThreadName();
            if (name.startsWith("Worker-Main") || name.startsWith("c2me-worker") || name.equals("Server thread") || name.equals("Render thread")) ids.add(info.getThreadId());
        }
        long[] all = new long[ids.size()];
        for (int i = 0; i < all.length; i++) all[i] = ids.get(i);
        return all;
    }

    private static String plain(String text) { return text.replaceAll("[\\\\\"\\p{Cntrl}]", ""); }
}
