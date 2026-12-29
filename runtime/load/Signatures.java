package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.security.CodeSigner;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import java.util.jar.*;

/**
 * The manifest of each archive and who signed its classes. A loader checks both at every start. For the game that is
 * the signature of 23,000 files, of which it then finds none unchanged. The table answers for the classes that it has,
 * and the loader reads an archive once somebody asks for more.
 */
public final class Signatures {
    private static final String QUESTION = "signatures ", VERIFIER = "cpw.mods.jarhandling.impl.SecureJarVerifier";
    /** The last class that the table gave to each thread. */
    static final ThreadLocal<byte[]> served = new ThreadLocal<>();
    /** Classes that have signers at the end of a linking run, and whether the loader said so itself. */
    static final Map<String, Boolean> kept = new ConcurrentHashMap<>();
    private static final Map<Path, Seen> seen = new ConcurrentHashMap<>();
    /** What keeps the signatures of an archive for the loader, which has them itself once somebody needed them. */
    private static final Map<Object, Known> waiting = Collections.synchronizedMap(new IdentityHashMap<>());

    private Signatures() {}

    private record Seen(Manifest manifest, boolean signed, Map<String, CodeSigner[]> files) {}

    /** In place of opening an archive for its manifest. */
    public static JarInputStream read(Path archive, OpenOption... options) throws IOException {
        var known = Table.linking() ? null : Found.about(QUESTION + archive.getFileName());
        if (known != null) return new Known(archive, known);
        var stream = new JarInputStream(new BufferedInputStream(Files.newInputStream(archive, options), 1 << 16));
        if (Table.linking()) {
            Object verifier = verify(stream);
            boolean signed = verifier != null && (boolean) ask("hasSignatures", verifier);
            seen.put(archive, new Seen(stream.getManifest(), signed, signed ? files(ask("getPendingSigners", verifier)) : Map.of()));
        }
        return stream;
    }

    /** The loader copies the manifest of a stream. The one from the table is its own already. */
    public static Manifest copy(Manifest manifest) { return manifest instanceof Later ? manifest : new Manifest(manifest); }

    /** This object is about to keep the signatures from this stream. */
    public static void keep(Object stream, Object owner) { if (stream instanceof Known known && known.signed) waiting.put(owner, known); }

    /** Whether the table knows who signed this class. */
    public static boolean knows(Object owner, String file, byte[] bytes) {
        var known = waiting.get(owner);
        if (known == null || known.read || bytes != served.get()) return false;
        known.asked.add(file);
        return true;
    }

    public static CodeSigner[] of(Object owner, String file) {
        var known = waiting.get(owner);
        return known != null && known.kept.contains(file) ? known.signers() : null;
    }

    /** Somebody asks for more than the table knows. */
    public static void need(Object owner) {
        var known = waiting.get(owner);
        if (known != null) synchronized (known) {
            if (known.reading || known.read) return;
            known.reading = true;
            try (var stream = new JarInputStream(new BufferedInputStream(Files.newInputStream(known.archive), 1 << 16))) {
                Object verifier = verify(stream);
                var pending = files(own(owner, "pendingSigners"));
                var verified = files(own(owner, "verifiedSigners"));
                pending.putAll(files(ask("getPendingSigners", verifier)));
                var signers = files(ask("getVerifiedSigners", verifier)).get(JarFile.MANIFEST_NAME);
                if (signers != null) verified.put(JarFile.MANIFEST_NAME, signers);
                state(owner, JarFile.MANIFEST_NAME, "VERIFIED", signers);
                var files = new HashSet<>(known.asked);
                if (known.scanned) files.addAll(known.kept);
                for (String file : files) {
                    if (!known.kept.contains(file)) {
                        state(owner, file, pending.containsKey(file) ? "INVALID" : "VERIFIED", null);
                        continue;
                    }
                    verified.put(file, pending.remove(file));
                    state(owner, file, "VERIFIED", verified.get(file));
                }
                known.read = true;
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            } catch (ReflectiveOperationException changed) {
                throw new IllegalStateException(changed);
            } finally {
                known.reading = false;
            }
        }
    }

    private static Object own(Object owner, String name) throws ReflectiveOperationException {
        var field = owner.getClass().getDeclaredField(name);
        field.setAccessible(true);
        return field.get(owner);
    }

    /** Every version keeps the same three things for a file, or two of them. */
    @SuppressWarnings({"unchecked", "rawtypes"})
    private static void state(Object owner, String file, String state, CodeSigner[] signers) throws ReflectiveOperationException {
        var made = Class.forName(owner.getClass().getName() + "$StatusData").getDeclaredConstructors()[0];
        made.setAccessible(true);
        var values = Arrays.stream(made.getParameterTypes()).map(type -> type == String.class ? file : type.isEnum() ? Enum.valueOf((Class) type, state) : signers).toArray();
        ((Map<String, Object>) own(owner, "statusData")).put(file, made.newInstance(values));
    }

    @SuppressWarnings("unchecked")
    private static Map<String, CodeSigner[]> files(Object signers) { return (Map<String, CodeSigner[]>) signers; }

    /** Reads an archive up to the end of its signature, as the loader does. */
    private static Object verify(JarInputStream stream) throws IOException {
        Object verifier = ask("getJarVerifier", stream);
        while (verifier != null && (boolean) ask("isParsingMeta", verifier) && stream.getNextJarEntry() != null) {}
        return verifier;
    }

    private static Object ask(String question, Object about) {
        try {
            var method = Class.forName(VERIFIER).getDeclaredMethod(question, Object.class);
            method.setAccessible(true);
            return method.invoke(null, about);
        } catch (ReflectiveOperationException changed) {
            throw new IllegalStateException(changed);
        }
    }

    /** An archive with classes of several signers stays with the loader. */
    static void record() throws IOException {
        for (var archive : seen.entrySet()) {
            var found = archive.getValue();
            var files = found.files.keySet().stream().filter(kept::containsKey).sorted().toList();
            var signers = new HashSet<List<CodeSigner>>();
            for (String file : files) signers.add(List.of(found.files.get(file)));
            if (signers.size() > 1) continue;
            var manifest = new ByteArrayOutputStream();
            if (found.manifest != null) {
                var rest = new Manifest(found.manifest);
                // Only the check of a signature needs the digests.
                if (found.signed) rest.getEntries().entrySet().removeIf(entry -> !entry.getKey().endsWith("/") && entry.getValue().keySet().stream().allMatch(key -> key.toString().endsWith("-Digest")));
                rest.write(manifest);
            }
            var who = new ByteArrayOutputStream();
            if (!files.isEmpty()) try (var out = new ObjectOutputStream(who)) { out.writeObject(found.files.get(files.get(0))); }
            var bytes = new ByteArrayOutputStream();
            var answer = new DataOutputStream(bytes);
            for (var part : List.of(manifest, who)) {
                answer.writeInt(part.size());
                part.writeTo(answer);
            }
            answer.writeBoolean(found.signed);
            answer.writeBoolean(!files.isEmpty() && files.stream().allMatch(kept::get));
            Found.text(answer, String.join("\n", files));
            Learned.fact(QUESTION + archive.getKey().getFileName(), bytes.toByteArray());
        }
    }

    /** Stands for the stream of an archive that nobody has to open. */
    private static final class Known extends JarInputStream {
        final Path archive;
        final boolean signed, scanned;
        final Set<String> kept, asked = ConcurrentHashMap.newKeySet();
        private final Manifest manifest;
        private final byte[] who;
        private CodeSigner[] signers;
        boolean reading;
        /** An answer that was promised before this is still given. */
        volatile boolean read;

        Known(Path archive, ByteBuffer answer) throws IOException {
            super(InputStream.nullInputStream(), false);
            this.archive = archive;
            byte[] text = part(answer);
            who = part(answer);
            signed = answer.get() != 0;
            scanned = answer.get() != 0;
            manifest = text.length == 0 ? null : new Later(text, signed ? archive : null);
            kept = Set.of(Found.text(answer).split("\n"));
        }

        private static byte[] part(ByteBuffer answer) {
            var part = new byte[answer.getInt()];
            answer.get(part);
            return part;
        }

        @Override public Manifest getManifest() { return manifest; }

        synchronized CodeSigner[] signers() {
            if (signers == null) try (var in = new ObjectInputStream(new ByteArrayInputStream(who))) {
                signers = (CodeSigner[]) in.readObject();
            } catch (IOException | ClassNotFoundException damaged) {
                throw new IllegalStateException(damaged);
            }
            return signers;
        }
    }

    /** A manifest whose digests are read once somebody wants them. */
    private static final class Later extends Manifest {
        private Path archive;

        Later(byte[] text, Path archive) throws IOException {
            super(new ByteArrayInputStream(text));
            this.archive = archive;
        }

        @Override public synchronized Map<String, Attributes> getEntries() {
            var entries = super.getEntries();
            if (archive != null) try (var stream = new JarInputStream(Files.newInputStream(archive), false)) {
                archive = null;
                entries.putAll(stream.getManifest().getEntries());
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
            return entries;
        }

        @Override public Attributes getAttributes(String name) {
            // Java asks this while it still reads the manifest.
            var known = super.getEntries().get(name);
            return known != null || name.endsWith("/") ? known : getEntries().get(name);
        }

        @Override public void write(OutputStream out) throws IOException {
            getEntries();
            super.write(out);
        }

        @Override public Object clone() { return new Manifest(this); }
        @Override public boolean equals(Object other) { return other instanceof Manifest manifest && getMainAttributes().equals(manifest.getMainAttributes()) && getEntries().equals(manifest.getEntries()); }
        @Override public int hashCode() { return getMainAttributes().hashCode() + getEntries().hashCode(); }
    }
}
