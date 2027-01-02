package look;

import java.io.*;
import java.lang.management.*;
import java.lang.reflect.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.zip.GZIPOutputStream;

/** Plays one path through the world and records every frame, every tick and every collection. */
final class Speed extends World {
    /** Pairs of milliseconds and microseconds. */
    static final class Rows {
        int[] at = new int[1 << 17], value = new int[1 << 17];
        int size;
        void add(int t, long v) {
            if (size == at.length) { at = Arrays.copyOf(at, size * 2); value = Arrays.copyOf(value, size * 2); }
            at[size] = t;
            value[size++] = (int) Math.min(v, Integer.MAX_VALUE);
        }
    }

    final Rows frames = new Rows(), ticks = new Rows(), collections = new Rows(), chunks = new Rows(), queue = new Rows(), inPicture = new Rows();
    final List<String> notes = Collections.synchronizedList(new ArrayList<>());
    volatile boolean over;
    private final OperatingSystemMXBean os = ManagementFactory.getOperatingSystemMXBean();
    private final ThreadMXBean threads = ManagementFactory.getThreadMXBean();
    private final List<GarbageCollectorMXBean> collectors = ManagementFactory.getGarbageCollectorMXBeans();

    /** Processor time in milliseconds: the process, the compilers, and each kind of Java thread. */
    void account(String phase) {
        Map<String, Long> used = new TreeMap<>();
        for (long id : threads.getAllThreadIds()) {
            ThreadInfo info = threads.getThreadInfo(id);
            long time = threads.getThreadCpuTime(id);
            if (info != null && time > 0) used.merge(info.getThreadName().replaceAll("[-# ]?\\d+$", ""), time / 1000000, Long::sum);
        }
        // Threads that stand in code of Axial, whatever they are called. The game's own threads can appear here while they use it.
        Set<String> own = new TreeSet<>();
        if (!phase.startsWith("in travel")) for (Map.Entry<Thread, StackTraceElement[]> thread : Thread.getAllStackTraces().entrySet()) for (StackTraceElement frame : thread.getValue())
            if (frame.getClassName().startsWith("axial.")) { own.add(thread.getKey().getName() + " in " + frame.getClassName() + "." + frame.getMethodName() + " " + thread.getKey().getState() + " " + Math.max(0, threads.getThreadCpuTime(thread.getKey().getId())) / 1000000 + " ms"); break; }
        MemoryUsage heap = ManagementFactory.getMemoryMXBean().getHeapMemoryUsage(), other = ManagementFactory.getMemoryMXBean().getNonHeapMemoryUsage();
        long meta = 0, held = 0;
        for (MemoryPoolMXBean pool : ManagementFactory.getMemoryPoolMXBeans()) if (pool.getName().equals("Metaspace")) { meta = pool.getUsage().getUsed(); held = pool.getUsage().getCommitted(); }
        long gc = 0, count = 0;
        for (GarbageCollectorMXBean c : collectors) { gc += c.getCollectionTime(); count += c.getCollectionCount(); }
        notes.add("{\"at\":" + Look.ms() + ",\"phase\":\"" + phase + "\",\"cpu\":" + ((com.sun.management.OperatingSystemMXBean) os).getProcessCpuTime() / 1000000
            + ",\"compile\":" + ManagementFactory.getCompilationMXBean().getTotalCompilationTime() + ",\"gc\":" + gc + ",\"gcs\":" + count
            + ",\"heap\":" + (heap.getUsed() >> 10) + ",\"committed\":" + (heap.getCommitted() >> 10) + ",\"other\":" + (other.getUsed() >> 10)
            + ",\"meta\":" + (meta >> 10) + ",\"held\":" + (held >> 10)
            + ",\"classes\":" + ManagementFactory.getClassLoadingMXBean().getTotalLoadedClassCount()
            + ",\"own\":\"" + String.join("; ", own).replaceAll("[\\\\\"]", "") + "\",\"threads\":" + json(used) + "}");
    }

    private static String json(Map<String, Long> map) {
        StringJoiner text = new StringJoiner(",", "{", "}");
        map.forEach((k, v) -> text.add("\"" + k.replaceAll("[\\\\\"]", "") + "\":" + v));
        return text.toString();
    }

    private void record() {
        try {
            boolean old = G.has("FrameTimer.loggedTimes");
            Object timer = old ? G.get(game, "Minecraft.frameTimer") : G.get(G.call(game, "Minecraft.getDebugOverlay"), "DebugScreenOverlay.frameTimeLogger");
            long[] logged = old ? (long[]) G.get(timer, "FrameTimer.loggedTimes") : null;
            long[][] samples = old ? null : (long[][]) G.get(timer, "LocalSampleLogger.samples");
            Field end = old ? G.f("FrameTimer.logEnd") : G.f("LocalSampleLogger.start"), size = old ? null : G.f("LocalSampleLogger.size");
            int length = old ? logged.length : samples.length, last = -1, tick = -1;
            Field count = G.f("MinecraftServer.tickCount"), times = G.f(G.has("MinecraftServer.tickTimes") ? "MinecraftServer.tickTimes" : "MinecraftServer.tickTimesNanos");
            Field levels = G.f("Minecraft.level"), servers = G.f("Minecraft.singleplayerServer");
            // The oldest versions only have the list itself.
            Field listed = G.has("ClientChunkCache.loaded") ? G.f("ClientChunkCache.loaded") : null, holds = listed == null ? null : G.f("ClientLevel.chunks");
            Method loaded = listed != null ? null : G.m("ClientChunkCache.getLoadedChunksCount"), source = listed != null ? null : G.m("ClientLevel.getChunkSource");
            Object server = null;
            long[] work = null, done = new long[collectors.size()];
            for (int i = 0; i < done.length; i++) done[i] = collectors.get(i).getCollectionCount();
            for (int round = 0; !over; round++) {
                Thread.sleep(15);
                int now = Look.ms(), next = old ? end.getInt(timer) : (end.getInt(timer) + size.getInt(timer)) % length;
                if (last < 0) last = next;
                for (; last != next; last = (last + 1) % length) frames.add(now, (old ? logged[last] : samples[last][0]) / 1000);
                // The oldest versions hold one for the title that never runs.
                Object running = servers.get(game);
                if (running != null && running != server) {
                    server = running;
                    work = (long[]) times.get(server);
                    tick = Math.max(1, count.getInt(server));
                } else if (server != null) for (int c = count.getInt(server); tick < c; tick++) ticks.add(now, work[tick % 100] / 1000);
                for (int i = 0; i < done.length; i++) {
                    long c = collectors.get(i).getCollectionCount();
                    if (c == done[i]) continue;
                    done[i] = c;
                    com.sun.management.GcInfo info = ((com.sun.management.GarbageCollectorMXBean) collectors.get(i)).getLastGcInfo();
                    if (info == null) continue;
                    long before = 0, after = 0;
                    for (Map.Entry<String, MemoryUsage> pool : info.getMemoryUsageBeforeGc().entrySet()) if (heap(pool.getKey())) before += pool.getValue().getUsed();
                    for (Map.Entry<String, MemoryUsage> pool : info.getMemoryUsageAfterGc().entrySet()) if (heap(pool.getKey())) after += pool.getValue().getUsed();
                    collections.add(now, info.getDuration());
                    notes.add("{\"at\":" + now + ",\"collection\":\"" + collectors.get(i).getName() + "\",\"ms\":" + info.getDuration() + ",\"before\":" + (before >> 10) + ",\"after\":" + (after >> 10) + "}");
                }
                if (round % 16 == 0) {
                    Object level = levels.get(game);
                    if (level != null) chunks.add(now, listed == null ? ((Number) loaded.invoke(source.invoke(level))).intValue() : size(listed.get(holds.get(level))));
                }
            }
        } catch (Throwable t) {
            Look.say("recorder failed " + t);
        }
    }

    private static int size(Object all) { return all instanceof Map ? ((Map<?, ?>) all).size() : ((Collection<?>) all).size(); }
    private static boolean heap(String pool) { return pool.contains("Eden") || pool.contains("Survivor") || pool.contains("Old") || pool.contains("Tenured") || pool.contains("ZHeap"); }

    private volatile long start;
    private volatile int phase;
    private double x, z;

    /** Where the player is depends on nothing but the time. */
    private void step() throws Exception {
        double t = (System.nanoTime() - start) / 1e9, y = number("y"), first = number("first"), speed = number("speed"), travel = number("travel");
        if (t < first) {
            double angle = t * 5.6 / 32;
            place(32 * Math.cos(angle), y, 32 * Math.sin(angle), (float) (t * 30 % 360 - 180), 25);
        } else {
            double angle = first * 5.6 / 32, along = (Math.min(t - first, travel) + flown + (from == 0 ? 0 : (System.nanoTime() - from) / 1e9)) * speed;
            place(x = 32 * Math.cos(angle) + along, y, z = 32 * Math.sin(angle), -90, 25);
        }
    }

    private void soon(Runnable work) {
        try { hand(game, work); } catch (Exception e) { Look.say("step failed " + e); }
    }

    private volatile double flown;
    private volatile long from;
    /** Goes on from where the long flight ended, or stops there. */
    void fly(boolean on) {
        if (!on) flown += (System.nanoTime() - from) / 1e9;
        from = on ? System.nanoTime() : 0;
    }

    private void until(double seconds) throws Exception {
        for (double left; (left = seconds - (System.nanoTime() - start) / 1e9) > 0;) Thread.sleep((long) Math.min(250, left * 1000 + 1));
    }

    void run() throws Exception {
        title();
        Thread recorder = new Thread(this::record, "Look recorder");
        recorder.setDaemon(true);
        recorder.start();
        account("title");
        Thread.sleep(Math.max(0, (long) (1000 * number("wait")) - (Look.ms() - shown)));
        // A start that was quicker can wait at the title until another one would have been there.
        while (Look.ms() < Integer.parseInt(Look.plan.getProperty("notbefore", "0"))) Thread.sleep(5);
        Baking lock = Baking.begin();
        Object waits = number("parks") > 0 ? Baking.record() : null;
        account("open");
        join("studied");
        Look.say("clock " + System.currentTimeMillis());
        start = System.nanoTime();
        account("first");
        ScheduledExecutorService clock = Executors.newSingleThreadScheduledExecutor(r -> { Thread t = new Thread(r, "Look steps"); t.setDaemon(true); return t; });
        clock.scheduleAtFixedRate(() -> soon(() -> { try { step(); } catch (Exception e) { Look.say("step failed " + e); } }), 0, 50, TimeUnit.MILLISECONDS);
        // The world counts as drawn once nothing waits to be drawn for a second.
        Object renderer = G.get(game, "Minecraft.levelRenderer");
        Method stats = G.m(G.has("LevelRenderer.getSectionStatistics") ? "LevelRenderer.getSectionStatistics" : "LevelRenderer.getChunkStatistics");
        Field left = G.has("LevelRenderer.chunksToUpdate") ? G.f("LevelRenderer.chunksToUpdate") : null;
        Method drawn = left != null ? null : G.m(G.has("LevelRenderer.hasRenderedAllSections") ? "LevelRenderer.hasRenderedAllSections" : "LevelRenderer.hasRenderedAllChunks");
        clock.scheduleAtFixedRate(() -> soon(() -> { try { queue.add(Look.ms(), (left != null ? size(left.get(renderer)) == 0 : (boolean) drawn.invoke(renderer)) ? 1 : 0); inPicture.add(Look.ms(), pieces(stats.invoke(renderer))); } catch (Exception e) { Look.say("drawn failed " + e); } }), 0, 100, TimeUnit.MILLISECONDS);
        double first = number("first"), travel = number("travel"), rest = number("rest"), stand = number("stand"), capped = number("capped");
        // Without a flight the first seconds in the world count.
        if (number("states") > 0 && travel == 0) states(first);
        for (double t = 10; t < first; t += 10) { until(t); account("in first"); }
        until(first);
        account("travel");
        Look.say("travel");
        if (number("stacks") > 0) { Thread stacks = new Thread(() -> stacks((long) (1000 * travel)), "Look stacks"); stacks.setDaemon(true); stacks.start(); }
        if (number("states") > 0 && travel > 0) states(travel);
        Integer samples = Integer.getInteger("look.samples");
        if (samples != null) Samples.begin(samples);
        biome();
        for (double t = 20; t < travel; t += 20) { until(first + t); account("in travel"); biome(); }
        until(first + travel);
        if (samples != null) Samples.call("stop");
        account("rest");
        Look.say("rest");
        until(first + travel + rest);
        write();
        if (number("busy") > 0) new Busy(this).run();
        account("stand");
        Look.say("stand");
        until(first + travel + rest + stand);
        account("capped");
        Look.say("capped");
        if (capped > 0) on(game, () -> { G.call(G.get(game, "Minecraft.window"), "Window.setFramerateLimit", 60); return null; });
        until(first + travel + rest + stand + capped);
        account("end");
        Look.say("end");
        over = true;
        recorder.join();
        clock.shutdownNow();
        if (waits != null) Baking.write(waits, Look.out + ".jfr");
        if (samples != null) Samples.write(Look.out + ".flight.jfr");
        write();
        collected("collected");
        if (number("reload") > 0) {
            reload();
            collected("collected after a reload");
        }
        if (lock != null) lock.end();
    }

    private static void states(double seconds) {
        Thread states = new Thread(() -> States.record((long) (1000 * seconds), (int) (1000 / number("states"))), "Look states");
        states.setDaemon(true);
        states.start();
    }

    private void collected(String when) throws Exception {
        System.gc();
        Thread.sleep(1000);
        System.gc();
        Thread.sleep(500);
        notes.clear();
        account(when);
        for (String line : notes) Look.say("memory " + line);
    }

    /** What the threads that make new land do: how often each method was at work, and how often old data was converted and for whom. */
    private void stacks(long ms) {
        Map<String, Integer> top = new HashMap<>(), own = new HashMap<>(), fixing = new HashMap<>();
        int all = 0, fixes = 0;
        for (long end = System.currentTimeMillis() + ms; System.currentTimeMillis() < end;) {
            List<Long> ids = new ArrayList<>();
            for (ThreadInfo info : threads.getThreadInfo(threads.getAllThreadIds())) if (info != null && info.getThreadName().contains("Worker-Main")) ids.add(info.getThreadId());
            for (int i = 0; i < 40; i++) {
                for (ThreadInfo info : threads.getThreadInfo(ids.stream().mapToLong(v -> v).toArray(), 200)) {
                    if (info == null || info.getThreadState() != Thread.State.RUNNABLE || info.getStackTrace().length == 0) continue;
                    all++;
                    String game = null, fixed = null;
                    boolean fixer = false;
                    for (StackTraceElement frame : info.getStackTrace()) {
                        String type = frame.getClassName(), name = type.replaceAll("[$/](\\$?Lambda|0x).*", "~") + "." + frame.getMethodName();
                        boolean library = type.startsWith("java.") || type.startsWith("jdk.") || type.startsWith("sun.") || type.startsWith("it.unimi") || type.startsWith("com.google");
                        if (game == null && !library) game = name;
                        if (type.startsWith("com.mojang.datafixers.") && !type.startsWith("com.mojang.datafixers.util.")) { fixer = true; fixed = null; }
                        else if (fixer && fixed == null && !library && !type.startsWith("com.mojang.")) fixed = name;
                    }
                    StackTraceElement first = info.getStackTrace()[0];
                    top.merge(first.getClassName().replaceAll("[$/](\\$?Lambda|0x).*", "~") + "." + first.getMethodName(), 1, Integer::sum);
                    if (game != null) own.merge(game, 1, Integer::sum);
                    if (fixer) { fixes++; fixing.merge(String.valueOf(fixed), 1, Integer::sum); }
                }
                try { Thread.sleep(20); } catch (InterruptedException e) { return; }
            }
        }
        Look.say("stacks all " + all + " fixing " + fixes);
        for (Object[] each : new Object[][]{{"fixing", fixing}, {"own", own}, {"top", top}}) {
            @SuppressWarnings("unchecked") Map<String, Integer> map = (Map<String, Integer>) each[1];
            map.entrySet().stream().sorted((a, b) -> b.getValue() - a.getValue()).limit(45).forEach(e -> Look.say("stacks " + each[0] + " " + e.getValue() + " " + e.getKey()));
        }
    }

    /** What the path crosses. */
    private void biome() {
        try {
            Look.say("at " + on(game, () -> {
                Object player = G.get(game, "Minecraft.player"), level = G.get(game, "Minecraft.level"), at = G.call(player, "Entity.blockPosition");
                if (G.has("Biome.name")) return at + " " + G.get(G.call(level, "Level.getBiome", at), "Biome.name");
                Object biome = G.call(level, "LevelReader.getBiome", at);
                return at + " " + (G.has("Holder") ? G.call(biome, "Holder.unwrapKey") : G.call(G.call(G.call(server(), "MinecraftServer.registryAccess"), "RegistryAccess.registryOrThrow", G.get(null, "Registry.BIOME_REGISTRY")), "Registry.getKey", biome));
            }));
        } catch (Throwable t) { Look.say("at unknown " + t); }
    }

    /** The game counts the pieces of land in its picture for its own overview: "C: 123/4567 ...". */
    private static int pieces(Object text) {
        java.util.regex.Matcher count = java.util.regex.Pattern.compile("C: (\\d+)").matcher(String.valueOf(text));
        return count.find() ? Integer.parseInt(count.group(1)) : -1;
    }

    void write() throws Exception {
        try (PrintWriter to = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(Look.out + ".rows.gz")), "UTF-8"))) {
            synchronized (notes) { for (String note : notes) to.println(note); }
            String[] names = {"frames", "ticks", "collections", "chunks", "drawn", "shown"};
            Rows[] all = {frames, ticks, collections, chunks, queue, inPicture};
            for (int k = 0; k < all.length; k++) {
                StringBuilder text = new StringBuilder("{\"rows\":\"" + names[k] + "\",\"at\":[");
                int last = 0;
                for (int i = 0; i < all[k].size; i++) { text.append(i == 0 ? "" : ",").append(all[k].at[i] - last); last = all[k].at[i]; }
                text.append("],\"value\":[");
                for (int i = 0; i < all[k].size; i++) text.append(i == 0 ? "" : ",").append(all[k].value[i]);
                to.println(text.append("]}"));
            }
        }
    }
}
