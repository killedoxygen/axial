package axial.link;

import java.io.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.spongepowered.asm.mixin.Mixins;
import org.spongepowered.asm.mixin.transformer.ClassInfo;

/** Decisions are made at the definition boundary. A refused prerequisite is terminal. */
final class Guard {
    private static final class Group {
        final String id;
        final List<Group> requires = new ArrayList<>();
        final Map<String, String> outputs;
        final Map<String, String> required;
        final Set<String> publicApi = new HashSet<>();
        String refusal;
        boolean linked;

        Group(DataInputStream in, Map<String, Group> prior) throws IOException {
            id = in.readUTF();
            for (int i = count(in, 64); i > 0; i--)
                requires.add(Objects.requireNonNull(prior.get(in.readUTF())));
            outputs = entries(in);
            required = entries(in);
            for (int i = count(in, 256); i > 0; i--) publicApi.add(in.readUTF());
            if (outputs.isEmpty() || !required.keySet().containsAll(outputs.keySet())) throw new IOException();
            // The loader exposes one final definition at a time. Never install half a coupled group.
            if (outputs.size() != 1) reject("non-atomic");
        }

        // The compiler resolved the complete graph. Class definition order is
        // arbitrary. A late supplier is usable only through its live runtime token.
        boolean refused() {
            if (refusal == null && !linked)
                for (Group prerequisite : requires)
                    if (prerequisite.refused()) reject("prerequisite:" + prerequisite.id);
            return refusal != null;
        }

        void reject(String reason) {
            if (refusal == null && !linked) refusal = reason;
        }
    }

    private static int count(DataInputStream in, int bound) throws IOException {
        int n = in.readInt();
        if (n < 0 || n > bound) throw new IOException();
        return n;
    }

    private static Map<String, String> entries(DataInputStream in) throws IOException {
        var entries = new TreeMap<String, String>();
        for (int i = count(in, 256); i > 0; i--)
            if (entries.put(in.readUTF(), in.readUTF()) != null) throw new IOException();
        return entries;
    }

    private final Map<String, Group> owners = new HashMap<>();
    private final Set<String> libraries = new HashSet<>();
    final String backend;
    private int accessBudget = 4 << 20;
    private int libraryBudget = 64 << 20;

    Guard() throws IOException {
        try (var in = new DataInputStream(Guard.class.getResourceAsStream("contract.bin"))) {
            backend = in.readUTF();
            for (int i = count(in, 512); i > 0; i--) libraries.add(in.readUTF());
            var groups = new HashMap<String, Group>();
            for (int i = count(in, 64); i > 0; i--) {
                Group group = new Group(in, groups);
                if (groups.put(group.id, group) != null) throw new IOException();
                for (String name : group.outputs.keySet())
                    if (owners.put(name, group) != null) throw new IOException();
            }
            if (owners.isEmpty() || in.read() != -1) throw new IOException();
        }
    }

    boolean owns(String name) { return owners.containsKey(name); }

    synchronized void reject(String reason) {
        for (Group group : owners.values()) group.reject(reason);
    }

    synchronized void targets(Collection<String> names, String reason) {
        for (String target : names) {
            String name = target.replace('.', '/');
            for (Group group : owners.values())
                if (!group.outputs.containsKey(name) && group.required.containsKey(name)
                        && !(reason.startsWith("access-") && group.publicApi.contains(name)))
                    group.reject(reason + ":" + name);
        }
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

    private static ClassNode decode(byte[] bytes) {
        ClassNode node = new ClassNode();
        new ClassReader(bytes).accept(node, ClassReader.EXPAND_FRAMES);
        return node;
    }

    private ClassNode verify(Group group, ClassNode target) throws Exception {
        var loader = Thread.currentThread().getContextClassLoader();
        ClassNode source = null;
        for (var entry : group.required.entrySet()) {
            String name = entry.getKey();
            byte[] bytes = read(loader.getResourceAsStream(name + ".class"), entry.getValue());
            if (bytes == null) {
                group.reject("input-drift:" + name);
                return null;
            }
            if (name.equals(target.name)) {
                source = decode(bytes);
                continue;
            }
            for (var mixin : Mixins.getMixinsForClass(name))
                if (!mixin.getClassName().equals("axial.boundary.Bindings")) group.reject("mixin:" + name);
            // ModLauncher does not call acceptTargets. Applied mixins alone omit pending helpers.
            if (backend.endsWith("forge")) {
                var info = ClassInfo.fromCache(name);
                if (info != null) {
                    var pending = ClassInfo.class.getDeclaredField("mixins");
                    if (!pending.trySetAccessible()) group.reject("unverified-mixins");
                    else if (!((Set<?>) pending.get(info)).isEmpty()) group.reject("mixin:" + name);
                }
            }
            if (group.refusal != null) return null;
        }
        return source;
    }

    synchronized boolean apply(ClassNode target) {
        Group group = owners.get(target.name);
        if (group == null || group.linked) return false;
        try {
            ClassNode source = group.refused() ? null : verify(group, target);
            if (group.refusal == null) {
                var bytes = read(Guard.class.getResourceAsStream(target.name + ".bin"), group.outputs.get(target.name));
                if (bytes == null) throw new IOException();
                String reason = Members.merge(target, source, decode(bytes));
                if (reason == null) group.linked = true;
                else group.reject(reason);
            }
        } catch (Exception | LinkageError failure) {
            group.reject("unverified-" + failure.getClass().getSimpleName());
        }
        if (Boolean.getBoolean("axial.diagnostics"))
            System.err.println("Axial runtime " + group.id + " " + (group.linked ? "linked" : "yielded:" + group.refusal));
        return group.linked;
    }
}
