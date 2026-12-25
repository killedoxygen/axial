package axial.link;

import java.io.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.spongepowered.asm.mixin.Mixins;
import org.spongepowered.asm.mixin.extensibility.IMixinInfo;
import org.spongepowered.asm.mixin.transformer.ClassInfo;

/** Decisions are made at the definition boundary. A refused prerequisite is terminal. */
final class Guard {
    private static final class Group {
        final String id;
        final List<Group> requires = new ArrayList<>();
        final String owner;
        final String output;
        final Map<String, int[][]> movable = new HashMap<>();
        final Map<String, String> required = new TreeMap<>();
        final Map<String, Set<String>> members = new HashMap<>();
        final Set<String> publicApi = new HashSet<>();
        String refusal;
        boolean linked;

        Group(DataInputStream in, Map<String, Group> prior) throws IOException {
            id = in.readUTF();
            for (int i = count(in, 64); i > 0; i--)
                requires.add(Objects.requireNonNull(prior.get(in.readUTF())));
            owner = in.readUTF();
            output = in.readUTF();
            for (int i = count(in, 512); i > 0; i--) {
                String method = in.readUTF();
                int[][] spans = new int[count(in, 512)][3];
                for (int[] span : spans) for (int j = 0; j < 3; j++) span[j] = count(in, 1 << 16);
                movable.put(method, spans);
            }
            for (int i = count(in, 256); i > 0; i--) {
                String name = in.readUTF();
                if (required.put(name, in.readUTF()) != null) throw new IOException();
                Set<String> keys = new HashSet<>();
                for (int j = count(in, 512); j > 0; j--) keys.add(in.readUTF() + in.readUTF());
                members.put(name, keys);
            }
            for (int i = count(in, 256); i > 0; i--) publicApi.add(in.readUTF());
            if (!required.containsKey(owner)) throw new IOException();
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

    /** Classes that must stay as the compiler read them. Losing one only returns the original order. */
    static final class Proof {
        final String owner, id;
        final Set<String> types = new LinkedHashSet<>();
        final String digest;
        String refusal;

        Proof(DataInputStream in) throws IOException {
            owner = in.readUTF();
            id = in.readUTF();
            for (int i = count(in, 4096); i > 0; i--) types.add(in.readUTF());
            digest = in.readUTF();
        }

        boolean holds(ClassLoader loader) throws Exception {
            MessageDigest hash = MessageDigest.getInstance("SHA-256");
            byte[] buffer = new byte[16384];
            int budget = 32 << 20;
            for (String name : types) try (InputStream source = open(loader, name)) {
                if (source == null) return false;
                for (int n; (n = source.read(buffer)) != -1;) {
                    if ((budget -= n) < 0) return false;
                    hash.update(buffer, 0, n);
                }
            }
            return digest.equals(hex(hash.digest()));
        }
    }

    private static int count(DataInputStream in, int bound) throws IOException {
        int n = in.readInt();
        if (n < 0 || n > bound) throw new IOException();
        return n;
    }

    private final Map<String, Group> owners = new HashMap<>();
    final List<Proof> proofs = new ArrayList<>();
    private final Map<String, Input> shared = new HashMap<>();
    private final Set<String> libraries = new HashSet<>();
    private final Set<String> announced = new HashSet<>();
    final String backend;
    private int accessBudget = 4 << 20;
    private int libraryBudget = 64 << 20;

    Guard() throws IOException {
        this(Guard.class.getResourceAsStream("contract.bin"));
    }

    Guard(InputStream contract) throws IOException {
        try (DataInputStream in = new DataInputStream(contract)) {
            backend = in.readUTF();
            for (int i = count(in, 512); i > 0; i--) libraries.add(in.readUTF());
            Map<String, Group> groups = new HashMap<>();
            for (int i = count(in, 64); i > 0; i--) {
                Group group = new Group(in, groups);
                if (groups.put(group.id, group) != null) throw new IOException();
                if (owners.put(group.owner, group) != null) throw new IOException();
            }
            while (in.readBoolean()) {
                Proof proof = new Proof(in);
                if (proofs.size() == 8 || !owners.containsKey(proof.owner)) throw new IOException();
                proofs.add(proof);
            }
            if (owners.isEmpty() || in.read() != -1) throw new IOException();
        }
    }

    boolean owns(String name) { return owners.containsKey(name); }

    synchronized void reject(String reason) {
        for (Group group : owners.values()) group.reject(reason);
        shared.clear();
    }

    synchronized void mixins(Set<String> names) {
        for (String target : names) {
            String name = target.replace('.', '/');
            for (Group group : owners.values())
                if (group.required.containsKey(name)) announced.add(name);
            for (Proof proof : proofs)
                if (proof.types.contains(name)) announced.add(name);
        }
    }

    private final Set<String> widened = new HashSet<>();
    private java.util.function.UnaryOperator<ClassVisitor> tweak;

    synchronized void widen(Set<?> targets, java.util.function.UnaryOperator<ClassVisitor> visitor) {
        for (Object name : targets) widened.add(((String) name).replace('.', '/'));
        tweak = visitor;
    }

    private void access(String name, String selector, String reason) {
        for (Proof proof : proofs) if (proof.types.contains(name)) proof.refusal = reason + ":" + name;
        for (Group group : owners.values()) {
            if (group.owner.equals(name) || !group.required.containsKey(name) || group.publicApi.contains(name)) continue;
            Set<String> members = group.members.get(name);
            if (members.isEmpty() || selector.isEmpty() || selector.contains("*")
                    || members.stream().anyMatch(key -> key.startsWith(selector))) group.reject(reason + ":" + name);
        }
    }

    /** Another transformer, by the classes that it wants. The class that an edit replaces is compared as it is by then. */
    synchronized void transformer(java.util.function.Predicate<String> wants) {
        for (Proof proof : proofs) for (String name : proof.types) if (proof.refusal == null && wants.test(name)) proof.refusal = "transformer:" + name;
        for (Group group : owners.values()) for (String name : group.required.keySet())
            if (!name.equals(group.owner) && wants.test(name)) group.reject("transformer:" + name);
        releaseInputs();
    }

    synchronized void access(InputStream source, boolean widener) throws IOException {
        try (InputStream in = source) {
            byte[] data = read(in, accessBudget + 1);
            if ((accessBudget -= data.length) < 0) throw new IOException();
            for (String line : new String(data, java.nio.charset.StandardCharsets.UTF_8).split("\\R")) {
                String[] words = line.split("#", 2)[0].replaceAll("^\\p{javaWhitespace}+|\\p{javaWhitespace}+$", "").split("\\s+");
                int index = widener ? 2 : 1;
                if (words.length <= index) continue;
                // Only use fully named targets. SRG remapping remains loader-owned.
                String selector = "";
                if (widener && words.length == 5) selector = words[3] + words[4];
                if (!widener && backend.equals("neoforge") && words.length == 3) selector = words[2];
                access(words[index].replace('.', '/'), selector, widener ? "access-widener" : "access-transformer");
            }
        } finally {
            releaseInputs();
        }
    }

    boolean compiledLibrary(Path path) throws Exception {
        try (InputStream in = Files.newInputStream(path)) {
            MessageDigest hash = MessageDigest.getInstance("SHA-256");
            byte[] buffer = new byte[16384];
            for (int n; (n = in.read(buffer)) != -1;) {
                if ((libraryBudget -= n) < 0) return false;
                hash.update(buffer, 0, n);
            }
            return libraries.contains(hex(hash.digest()));
        }
    }

    // Retain only the declarations used by Conflicts. A class can carry large
    // annotation graphs and attributes even when method code is skipped.
    static final class Input extends ClassVisitor {
        final String digest;
        final byte[] bytes;
        private ClassNode header;

        Input(String digest, byte[] bytes) {
            super(Opcodes.ASM9);
            this.digest = digest;
            this.bytes = bytes;
        }

        ClassNode header() {
            if (header != null) return header;
            header = new ClassNode();
            boolean retain = false;
            try {
                new ClassReader(bytes).accept(this, Conflicts.HEADERS);
                retain = header.fields.size() + header.methods.size() + header.interfaces.size() <= 256;
                return header;
            } finally {
                if (!retain) header = null;
            }
        }

        @Override public void visit(int version, int access, String name, String signature, String parent, String[] interfaces) {
            header.visit(version, access, name, null, parent, interfaces);
        }

        @Override public FieldVisitor visitField(int access, String name, String desc, String signature, Object value) {
            header.visitField(access, name, desc, null, null);
            return null;
        }

        @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] exceptions) {
            header.visitMethod(access, name, desc, null, null);
            return null;
        }
    }

    private static String hex(byte[] digest) {
        StringBuilder text = new StringBuilder(digest.length * 2);
        for (byte b : digest)
            text.append(Character.forDigit((b & 255) >>> 4, 16)).append(Character.forDigit(b & 15, 16));
        return text.toString();
    }

    private static byte[] read(InputStream source, int limit) throws IOException {
        byte[] bytes = new byte[Math.min(8192, limit)];
        int n = 0;
        while (n < limit) {
            if (n == bytes.length) bytes = Arrays.copyOf(bytes, Math.min(limit, n * 2));
            int got = source.read(bytes, n, bytes.length - n);
            if (got < 0) break;
            if (got == 0) throw new IOException();
            n += got;
        }
        return n == bytes.length ? bytes : Arrays.copyOf(bytes, n);
    }

    private static byte[] read(InputStream source, String expected) throws Exception {
        byte[] data = read(source, (8 << 20) + 1);
        if (data.length > 8 << 20) return null;
        String digest = hex(MessageDigest.getInstance("SHA-256").digest(data));
        return expected.equals(digest) ? data : null;
    }

    private boolean pending(String name, Group except) {
        for (Group group : owners.values())
            if (group != except && !group.linked && group.refusal == null && group.required.containsKey(name))
                return true;
        return false;
    }

    private void releaseInputs() {
        shared.keySet().removeIf(name -> !pending(name, null));
    }

    /**
     * The class that a loader would define. That of Forge up to 1.16.5 defines its own but asks its parent first for a
     * resource, and there the original game has some classes with the same names.
     */
    private static InputStream open(ClassLoader loader, String name) throws IOException {
        java.net.URL own = null;
        try {
            java.lang.reflect.Method find = loader.getClass().getDeclaredMethod("findResource", String.class);
            find.setAccessible(true);
            own = (java.net.URL) find.invoke(loader, name + ".class");
        } catch (ReflectiveOperationException | RuntimeException absent) {
            // Every other loader starts with its own.
        }
        return own == null ? loader.getResourceAsStream(name + ".class") : own.openStream();
    }

    private Input input(Group group, String name, String expected, ClassLoader loader) throws Exception {
        try (InputStream source = open(loader, name)) {
            if (source == null) return null;
            Input prior = shared.get(name);
            // A loader can serve different bytes at the next definition boundary.
            if (prior != null && prior.digest.equals(expected))
                return Arrays.equals(prior.bytes, read(source, prior.bytes.length + 1)) ? prior : null;
            byte[] bytes = read(source, expected);
            if (bytes == null) return null;
            if (bytes.length > (32 << 10) || shared.size() >= 8 || !pending(name, group))
                return new Input(expected, bytes);
            Input input = new Input(expected, bytes.clone());
            shared.put(name, input);
            return input;
        }
    }

    private static ClassNode decode(byte[] bytes) {
        ClassNode node = new ClassNode();
        new ClassReader(bytes).accept(node, ClassReader.EXPAND_FRAMES);
        return node;
    }

    private ClassNode verify(Group group, ClassNode target) throws Exception {
        ClassLoader loader = Thread.currentThread().getContextClassLoader();
        Input source = null;
        for (Map.Entry<String, String> entry : group.required.entrySet()) {
            String name = entry.getKey();
            Input input = input(group, name, entry.getValue(), loader);
            if (input == null) {
                group.reject("input-drift:" + name);
                return null;
            }
            if (name.equals(target.name)) {
                source = input;
                continue;
            }
            if (widened.contains(name) && !group.publicApi.contains(name)) {
                ClassNode changed = new ClassNode();
                new ClassReader(input.bytes).accept(tweak.apply(changed), Conflicts.HEADERS);
                if (Conflicts.widened(input.header(), changed, group.members.get(name))) {
                    group.reject("access-widener:" + name);
                    return null;
                }
            }
            Set<IMixinInfo> mixins = foreign(name);
            if (mixins.isEmpty() && announced.contains(name)) group.reject("unknown-mixin:" + name);
            if (!mixins.isEmpty() && Conflicts.any(mixins, input.header(), group.members.get(name)))
                group.reject("mixin:" + name);
            if (group.refusal != null) return null;
        }
        return decode(source.bytes);
    }

    private static Set<IMixinInfo> foreign(String name) throws ReflectiveOperationException {
        Set<IMixinInfo> mixins = new HashSet<>(Mixins.getMixinsForClass(name));
        // Applied mixins alone omit pending helpers on both loader families.
        ClassInfo info = ClassInfo.fromCache(name);
        if (info != null) {
            java.lang.reflect.Field pending = ClassInfo.class.getDeclaredField("mixins");
            pending.setAccessible(true);
            for (Object value : (Set<?>) pending.get(info)) mixins.add((IMixinInfo) value);
        }
        mixins.removeIf(m -> m.getClassName().startsWith("axial.boundary."));
        return mixins;
    }

    /** Every mod is known by now. The game starts while another thread compares the classes themselves. */
    void prove(String owner) throws ReflectiveOperationException {
        ClassLoader loader = Thread.currentThread().getContextClassLoader();
        for (Proof proof : proofs) {
            if (!proof.owner.equals(owner)) continue;
            if (proof.refusal == null) proof.refusal = changed(proof.types);
            if (proof.refusal != null) report(proof.id, proof.refusal);
            else axial.runtime.Startup.expect(proof.id, () -> {
                boolean holds = proof.holds(loader);
                report(proof.id, holds ? null : "input-drift");
                return holds;
            });
        }
    }

    private String changed(Set<String> types) throws ReflectiveOperationException {
        for (String name : types) {
            Group group = owners.get(name);
            if (group != null && group.refused()) return "refused:" + name;
            if (widened.contains(name)) return "access-widener:" + name;
            if (announced.contains(name) || !foreign(name).isEmpty()) return "mixin:" + name;
        }
        return null;
    }

    private static void report(String id, String refusal) {
        if (Boolean.getBoolean("axial.diagnostics"))
            System.err.println("Axial runtime " + id + " " + (refusal == null ? "linked" : "yielded:" + refusal));
    }

    synchronized boolean apply(ClassNode target) {
        Group group = owners.get(target.name);
        if (group == null || group.linked) return false;
        try {
            ClassNode source = group.refused() ? null : verify(group, target);
            if (group.refusal == null) {
                byte[] bytes;
                try (InputStream stream = Guard.class.getResourceAsStream(target.name + ".bin")) {
                    if (stream == null) throw new IOException();
                    bytes = read(stream, group.output);
                }
                if (bytes == null) throw new IOException();
                String reason = Members.merge(target, source, decode(bytes), group.movable);
                if (reason == null) group.linked = true;
                else group.reject(reason);
                if (group.linked) prove(target.name);
            }
        } catch (Exception | LinkageError failure) {
            group.reject("unverified-" + failure.getClass().getSimpleName());
        } finally {
            releaseInputs();
        }
        report(group.id, group.linked ? null : group.refusal);
        return group.linked;
    }
}
