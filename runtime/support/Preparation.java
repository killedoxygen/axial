package axial.runtime;

import java.io.*;
import java.net.*;
import java.nio.channels.SocketChannel;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;
import java.util.zip.*;

/**
 * What the first reload computes once. Everything ends with that reload. Only the listing of the bundled
 * pack crosses the process boundary, and only when a launcher offers one bounded exchange.
 */
public final class Preparation {
    static volatile Preparation active;
    private static boolean started;
    private static final boolean PROFILE = Boolean.getBoolean("axial.diagnostics");
    private static final int WIRE_LIMIT = 6 << 20, NAMES = 48000;
    private static final int FORMAT = 0x41585002;
    private static Thread worker;
    private static final CompletableFuture<Boolean> done = new CompletableFuture<>();
    private final Map<String, List<String>> listings = new TreeMap<>();
    final Models.Predicates predicates = new Models.Predicates();
    private Shaders shaders;
    private int names, hits;
    private boolean changed;

    synchronized List<String> listing(String root) {
        List<String> known = listings.get(root);
        if (known != null) hits++;
        return known;
    }

    synchronized void keep(String root, List<String> found) {
        for (String name : found) if (!PackIndex.valid(name)) return;
        if (found.isEmpty() || found.size() > NAMES - names || listings.putIfAbsent(root, found) != null) return;
        names += found.size();
        changed = true;
    }

    /** Shaders belong to one source. The preloaded interface and the reload each have their own. */
    synchronized Shaders shaders(Object compiler, Object source, Object device) {
        if (shaders == null || !shaders.serves(compiler, source, device)) shaders = new Shaders(compiler, source, device);
        return shaders;
    }

    private synchronized String report() {
        return "listings=" + hits + "/" + listings.size() + " predicates=" + predicates.hits()
            + " shaders=" + (shaders == null ? 0 : shaders.hits());
    }

    /** The entry point starts this and so does the reload, because either can be missing. */
    public static synchronized void start() {
        if (started) return;
        started = true;
        Preparation reload = active = new Preparation();
        try {
            String ticket = System.getenv("AXIAL_PREPARATION");
            if (ticket == null || ticket.length() > 40 || Runtime.getRuntime().maxMemory() < 768L << 20) return;
            worker = new Thread(() -> reload.exchange(ticket), "Axial preparation");
            worker.setDaemon(true);
            worker.start();
        } catch (RuntimeException | OutOfMemoryError unavailable) {
            worker = null;
        }
    }

    public static synchronized void finishWith(CompletableFuture<?> reload) {
        if (done.isDone()) return;
        Thread io = worker;
        worker = null;
        reload.whenComplete((v, failure) -> {
            Preparation ended = active;
            active = null;
            done.complete(failure == null);
            if (PROFILE && ended != null) System.err.println("Axial reload reuse " + ended.report());
            boolean interrupted = false;
            while (io != null && io.isAlive()) {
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

    private void exchange(String ticket) {
        try (Socket socket = loopback()) {
            int port = Integer.parseInt(ticket.substring(0, ticket.indexOf('/')));
            socket.connect(new InetSocketAddress(InetAddress.getByAddress(new byte[]{127,0,0,1}), port), 1000);
            socket.setSoTimeout(3000);
            DataOutputStream out = new DataOutputStream(socket.getOutputStream());
            out.write(ticket.getBytes(StandardCharsets.US_ASCII));
            DataInputStream in = new DataInputStream(socket.getInputStream());
            int size = in.readInt();
            if (size < 0 || size > WIRE_LIMIT) return;
            byte[] wire = new byte[size];
            in.readFully(wire);
            receive(wire);
            if (!done.get(55, TimeUnit.SECONDS)) return;
            byte[] data = encode();
            out.writeInt(data.length);
            out.write(data);
        } catch (Exception | LinkageError unavailable) {
            if (PROFILE) System.err.println("Axial preparation unavailable " + unavailable.getClass().getSimpleName());
        }
    }

    /** Take a whole snapshot or none of it. A listing that the reload already made is newer. */
    void receive(byte[] wire) {
        Map<String, List<String>> known = new TreeMap<>();
        int total = 0;
        try (DataInputStream in = new DataInputStream(new BufferedInputStream(
                new InflaterInputStream(new ByteArrayInputStream(wire))))) {
            if (in.readInt() != FORMAT) return;
            for (int roots = in.readUnsignedByte(); roots > 0; roots--) {
                String root = in.readUTF();
                int count = in.readInt();
                if (count <= 0 || count > NAMES - total) return;
                total += count;
                List<String> found = new ArrayList<>(count);
                for (; count > 0; count--) {
                    String name = in.readUTF();
                    if (!PackIndex.valid(name)) return;
                    found.add(name);
                }
                if (known.put(root, found) != null) return;
            }
            if (in.read() != -1) return;
        } catch (IOException damaged) {
            return;
        }
        synchronized (this) {
            if (!listings.isEmpty()) return;
            listings.putAll(known);
            names = total;
        }
    }

    synchronized byte[] encode() throws IOException {
        if (!changed || listings.size() > 255) return new byte[0];
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        Deflater compressor = new Deflater(Deflater.BEST_SPEED);
        try (DataOutputStream out = new DataOutputStream(new BufferedOutputStream(
                new DeflaterOutputStream(bytes, compressor)))) {
            out.writeInt(FORMAT);
            out.writeByte(listings.size());
            for (Map.Entry<String, List<String>> listing : listings.entrySet()) {
                out.writeUTF(listing.getKey());
                out.writeInt(listing.getValue().size());
                for (String name : listing.getValue()) out.writeUTF(name);
            }
        } finally {
            compressor.end();
        }
        return bytes.size() > WIRE_LIMIT ? new byte[0] : bytes.toByteArray();
    }
}
