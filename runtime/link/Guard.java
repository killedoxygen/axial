package axial.link;

import java.io.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.spongepowered.asm.mixin.Mixins;
import org.spongepowered.asm.mixin.transformer.ClassInfo;

/** One decision for the entire state graph, before the loader defines its owner. */
final class Guard {
    private final Map<String, String> required = new TreeMap<>();
    private final Set<String> libraries = new HashSet<>();
    private final String output;
    final String backend;
    final String owner;
    private String refusal;
    private boolean decided;
    private int accessBudget = 4 << 20;
    private int libraryBudget = 64 << 20;

    Guard() throws IOException {
        try (var in = new DataInputStream(Guard.class.getResourceAsStream("contract.bin"))) {
            backend = in.readUTF();
            owner = in.readUTF();
            output = in.readUTF();
            int count = in.readInt();
            if (count < 0 || count > 512) throw new IOException();
            while (count-- > 0) libraries.add(in.readUTF());
            int size = in.readInt();
            if (size < 1 || size > 256) throw new IOException();
            while (size-- > 0) required.put(in.readUTF(), in.readUTF());
            if (!required.containsKey(owner) || in.read() != -1) throw new IOException();
        }
    }

    void reject(String reason) {
        if (refusal == null) refusal = reason;
    }

    void targets(Collection<String> names, String reason) {
        for (String name : names)
            if (required.containsKey(name.replace('.', '/'))) reject(reason);
    }

    void access(Path path, boolean widener) throws IOException {
        try (var in = Files.newInputStream(path)) {
            byte[] data = in.readNBytes(accessBudget + 1);
            if ((accessBudget -= data.length) < 0) throw new IOException();
            for (String line : new String(data, java.nio.charset.StandardCharsets.UTF_8).split("\\R")) {
                var words = line.split("#", 2)[0].strip().split("\\s+");
                int index = widener ? 2 : 1;
                if (words.length > index)
                    targets(List.of(words[index]), widener ? "access-widener" : "access-transformer");
            }
        }
    }

    boolean compiledLibrary(Path path) throws Exception {
        try (var in = Files.newInputStream(path)) {
            MessageDigest hash = MessageDigest.getInstance("SHA-256");
            byte[] buffer = new byte[16384];
            for (int n; (n = in.read(buffer)) != -1;) {
                if ((libraryBudget -= n) < 0) return false;
                hash.update(buffer, 0, n);
            }
            return libraries.contains(HexFormat.of().formatHex(hash.digest()));
        }
    }

    private static byte[] read(InputStream source, String expected) throws Exception {
        if (source == null) return null;
        try (source) {
            byte[] data = source.readNBytes((8 << 20) + 1);
            if (data.length > 8 << 20) return null;
            String digest = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(data));
            return expected.equals(digest) ? data : null;
        }
    }

    // Different readers can expand frames and omit line numbers or local variables.
    private static byte[] shape(ClassNode node) {
        var encoded = new ClassWriter(0);
        node.accept(encoded);
        var normalized = new ClassWriter(0);
        ClassNode copy = new ClassNode();
        new ClassReader(encoded.toByteArray()).accept(copy, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        copy.accept(normalized);
        return normalized.toByteArray();
    }

    private static ClassNode decode(byte[] bytes) {
        ClassNode node = new ClassNode();
        new ClassReader(bytes).accept(node, ClassReader.EXPAND_FRAMES);
        return node;
    }

    private void verify(ClassNode target) throws Exception {
        var loader = Thread.currentThread().getContextClassLoader();
        for (var entry : required.entrySet()) {
            String name = entry.getKey();
            for (var mixin : Mixins.getMixinsForClass(name))
                if (!mixin.getClassName().equals("axial.boundary.States")) reject("mixin");
            // ModLauncher does not call acceptTargets. Applied mixins alone omit pending helpers.
            if (backend.endsWith("forge")) {
                var info = ClassInfo.fromCache(name);
                if (info != null) {
                    var pending = ClassInfo.class.getDeclaredField("mixins");
                    if (!pending.trySetAccessible()) reject("unverified-mixins");
                    else if (!((Set<?>) pending.get(info)).isEmpty()) reject("mixin");
                }
            }
            if (refusal != null) return;
            var bytes = read(loader.getResourceAsStream(name + ".class"), entry.getValue());
            if (bytes == null) {
                reject("input-drift");
                return;
            }
            if (name.equals(owner) && !Arrays.equals(shape(target), shape(decode(bytes))))
                reject("changed-owner");
        }
    }

    synchronized boolean apply(ClassNode target) {
        if (decided) return false;
        decided = true;
        try {
            if (refusal == null) verify(target);
            if (refusal == null) {
                byte[] bytes = read(Guard.class.getResourceAsStream("state.bin"), output);
                if (bytes == null) throw new IOException();
                var linked = decode(bytes);
                if (!target.name.equals(owner) || !linked.name.equals(owner) || linked.version != target.version)
                    throw new IOException();
                target.methods = linked.methods;
            }
        } catch (Exception | LinkageError failure) {
            reject("unverified-" + failure.getClass().getSimpleName());
        }
        if (Boolean.getBoolean("axial.diagnostics"))
            System.err.println("Axial runtime state_construction " + (refusal == null ? "linked" : "yielded:" + refusal));
        return refusal == null;
    }
}
