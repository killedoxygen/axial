package axial.runtime;

import java.io.*;
import java.net.*;
import java.nio.channels.SocketChannel;
import java.nio.charset.StandardCharsets;
import java.security.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.zip.*;

/** One bounded startup snapshot. Only primitive data crosses the process boundary. */
public final class Preparation {
    // Append new sections. A recipe change expires only its own section.
    enum Kind {
        PACK(1), MODEL(3), FONT(1), PIXELS(2), WINDING(2);

        final int schema;
        Kind(int schema) { this.schema = schema; }
    }
    static volatile Preparation active;
    private static boolean started;
    private static final boolean PROFILE = Boolean.getBoolean("axial.diagnostics");
    private final int[][] samples = PROFILE ? new int[Kind.values().length][2] : null;

    void sample(Kind kind, boolean hit) {
        if (PROFILE) synchronized (samples) {
            samples[kind.ordinal()][hit ? 0 : 1]++;
        }
    }

    private Shaders shaders;

    synchronized Shaders shaders(Object compiler, Object source, Object device) {
        if (shaders == null) shaders = new Shaders(compiler, source, device);
        return shaders;
    }

    private void report() {
        if (PROFILE && shaders != null) System.err.println("Axial shader hits=" + shaders.hits());
        if (PROFILE) for (Kind kind : Kind.values()) {
            int[] row = samples[kind.ordinal()];
            System.err.println("Axial preparation " + kind + " hits=" + row[0] + " misses=" + row[1]);
        }
    }

    static final int LIMIT = 9 << 20;
    private static final int WIRE_LIMIT = 6 << 20;
    private static final int FORMAT = 0x41585001;
    private static final int MAX_ENTRIES = 12000;
    private static Thread worker;
    private static final CompletableFuture<Boolean> done = new CompletableFuture<>();
    private final Map<Key, byte[]> entries = new ConcurrentHashMap<>();
    private int remaining = LIMIT;
    private boolean changed;
    private volatile Winding winding;
    final PackIndex packs = new PackIndex();
    final Models.Predicates predicates = new Models.Predicates();

    Winding winding() {
        Winding data = winding;
        if (data == null) synchronized (this) {
            if (winding == null) winding = new Winding(this);
            data = winding;
        }
        return data;
    }

    synchronized void replace(Key key, byte[] bytes) {
        byte[] previous = entries.get(key);
        if (previous == null) {
            put(key, bytes);
            return;
        }
        int growth = bytes.length - previous.length;
        if (growth > remaining || Arrays.equals(previous, bytes)) return;
        entries.put(key, bytes);
        remaining -= growth;
        changed = true;
    }

    static final class Key {
        final Kind kind;
        final byte[] digest;

        Key(Kind kind, byte[] input) {
            this(kind, input, input.length);
        }

        Key(Kind kind, byte[] input, int length) {
            this.kind = kind;
            try {
                MessageDigest hash = MessageDigest.getInstance("SHA-256");
                hash.update(input, 0, length);
                digest = hash.digest();
            } catch (NoSuchAlgorithmException impossible) {
                throw new AssertionError(impossible);
            }
        }

        Key(Kind kind, DataInput in) throws IOException {
            this.kind = kind;
            digest = new byte[32];
            in.readFully(digest);
        }

        @Override public int hashCode() { return Arrays.hashCode(digest); }
        @Override public boolean equals(Object other) {
            if (!(other instanceof Key)) return false;
            Key key = (Key) other;
            return kind == key.kind && Arrays.equals(digest, key.digest);
        }
    }

    byte[] get(Key key) { return entries.get(key); }

    synchronized void put(Key key, byte[] bytes) {
        int cost = bytes.length + 192;
        if (cost > remaining || entries.size() >= MAX_ENTRIES || entries.putIfAbsent(key, bytes) != null) return;
        remaining -= cost;
        changed = true;
    }

    public static synchronized void start() {
        if (started) return;
        started = true;
        try {
            String ticket = System.getenv("AXIAL_PREPARATION");
            if (ticket == null || ticket.length() > 40 || Runtime.getRuntime().maxMemory() < 768L << 20) return;
            worker = new Thread(() -> exchange(ticket), "Axial preparation");
            worker.setDaemon(true);
            worker.start();
        } catch (RuntimeException | OutOfMemoryError unavailable) {
            worker = null;
        }
    }

    public static synchronized void finishWith(CompletableFuture<?> reload) {
        Thread io = worker;
        if (io == null) return;
        worker = null;
        reload.whenComplete((v, failure) -> {
            synchronized (done) {
                active = null;
                done.complete(failure == null);
            }
            boolean interrupted = false;
            while (io.isAlive()) {
                try {
                    io.join(250);
                } catch (InterruptedException retry) {
                    interrupted = true;
                }
                // A slow peer cannot keep a channel open beyond the reload.
                if (io.isAlive()) io.interrupt();
            }
            if (interrupted) Thread.currentThread().interrupt();
        });
    }

    // Match the launcher's IPv4 listener. A dual-stack socket can be refused even
    // when the OS permits IPv4 loopback. Older VMs lack the protocol-family API.
    private static Socket loopback() throws ReflectiveOperationException {
        try {
            return ((SocketChannel) SocketChannel.class.getMethod("open", ProtocolFamily.class)
                .invoke(null, StandardProtocolFamily.INET)).socket();
        } catch (NoSuchMethodException unavailable) {
            return new Socket(Proxy.NO_PROXY);
        }
    }

    private static void exchange(String ticket) {
        try (Socket socket = loopback()) {
            int port = Integer.parseInt(ticket.substring(0, ticket.indexOf('/')));
            socket.connect(new InetSocketAddress(InetAddress.getByAddress(new byte[]{127,0,0,1}), port), 1000);
            socket.setSoTimeout(3000);
            DataOutputStream out = new DataOutputStream(socket.getOutputStream());
            out.write(ticket.getBytes(StandardCharsets.US_ASCII));
            DataInputStream in = new DataInputStream(socket.getInputStream());
            int size = in.readInt();
            if (size < 0 || size > WIRE_LIMIT) return;
            Preparation cache = receive(in, size);
            synchronized (done) {
                if (done.isDone()) return;
                active = cache;
            }
            if (!done.get(55, TimeUnit.SECONDS)) return;
            byte[] data = cache.encode();
            cache.report();
            out.writeInt(data.length);
            out.write(data);
        } catch (Exception | LinkageError unavailable) {
            if (PROFILE) System.err.println("Axial preparation unavailable " + unavailable.getClass().getSimpleName());
        } finally {
            active = null;
        }
    }

    static Preparation receive(DataInputStream wire, int size) throws IOException {
        if (size == 0) return new Preparation();
        if (size < 0 || size > WIRE_LIMIT) return new Preparation();
        byte[] source = new byte[size];
        wire.readFully(source);
        try (DataInputStream in = new DataInputStream(new BufferedInputStream(
                new InflaterInputStream(new ByteArrayInputStream(source))))) {
            if (in.readInt() != FORMAT) return new Preparation();
            Preparation cache = new Preparation();
            int count = in.readInt();
            if (count < 0 || count > MAX_ENTRIES) return new Preparation();
            int budget = LIMIT;
            Kind[] kinds = Kind.values();
            for (int i = 0; i < count; i++) {
                int id = in.readUnsignedByte(), schema = in.readUnsignedByte();
                if (id >= kinds.length) return new Preparation();
                Key key = new Key(kinds[id], in);
                int n = in.readInt();
                if (n < 0 || n + 192L > budget) return new Preparation();
                budget -= n + 192;
                if (schema != key.kind.schema) {
                    if (in.skipBytes(n) != n) throw new EOFException();
                    continue;
                }
                byte[] bytes = new byte[n];
                in.readFully(bytes);
                if (cache.entries.put(key, bytes) != null) return new Preparation();
                cache.remaining -= n + 192;
            }
            if (in.read() == -1) return cache;
        } catch (IOException corrupt) {
            // Discard the whole snapshot on a truncated or damaged stream.
        }
        return new Preparation();
    }

    synchronized byte[] encode() throws IOException {
        if (winding != null) winding.save(this);
        if (!changed) return new byte[0];
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        Deflater compressor = new Deflater(Deflater.BEST_SPEED);
        try (DataOutputStream out = new DataOutputStream(new BufferedOutputStream(
                new DeflaterOutputStream(bytes, compressor)))) {
            out.writeInt(FORMAT);
            out.writeInt(entries.size());
            for (Map.Entry<Key, byte[]> entry : entries.entrySet()) {
                out.writeByte(entry.getKey().kind.ordinal());
                out.writeByte(entry.getKey().kind.schema);
                out.write(entry.getKey().digest);
                out.writeInt(entry.getValue().length);
                out.write(entry.getValue());
            }
        } finally {
            compressor.end();
        }
        return bytes.size() > WIRE_LIMIT ? new byte[0] : bytes.toByteArray();
    }
}
