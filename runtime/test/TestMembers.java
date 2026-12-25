package axial.link;

import java.io.*;
import java.lang.reflect.Proxy;
import java.nio.file.*;
import java.security.MessageDigest;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.spongepowered.asm.mixin.extensibility.IMixinInfo;
import static org.objectweb.asm.Opcodes.*;

/** Exercise the actual publication boundary independently of loader discovery. */
public final class TestMembers {
    private static ClassNode owner() {
        var node = new ClassNode();
        node.visit(V17, ACC_PUBLIC, "Owner", null, "java/lang/Object", null);
        node.visitField(ACC_PRIVATE | ACC_FINAL, "value", "I", null, null);
        for (String name : new String[]{"target", "helper", "unrelated"}) {
            var method = node.visitMethod(ACC_PRIVATE | ACC_STATIC, name, "()I", null, null);
            if (name.equals("target")) method.visitMethodInsn(INVOKESTATIC, "Owner", "helper", "()I", false);
            else method.visitInsn(ICONST_0);
            method.visitInsn(IRETURN);
            method.visitMaxs(1, 0);
        }
        return node;
    }

    private static void change(ClassNode node, int index, int op) {
        var code = node.methods.get(index).instructions;
        code.set(code.getFirst(), new InsnNode(op));
    }

    private static void conflicts() {
        var source = owner();
        var required = Set.of("target()I", "valueI");
        var live = owner();
        live.methods.get(2).access = ACC_PUBLIC | ACC_STATIC;
        assert !Conflicts.widened(source, live, required);
        live.fields.get(0).access = ACC_PUBLIC;
        assert Conflicts.widened(source, live, required);
        var mixin = new ClassNode();
        var hook = new MethodNode(ACC_PRIVATE, "hook", "()V", null, null);
        mixin.methods.add(hook);
        for (String kind : List.of("Inject", "Redirect", "ModifyArg", "ModifyArgs", "ModifyVariable", "ModifyConstant")) {
            var a = new AnnotationNode("Lorg/spongepowered/asm/mixin/injection/" + kind + ";");
            hook.visibleAnnotations = List.of(a);
            a.values = List.of("method", List.of("named"));
            assert !Conflicts.touches(mixin, source, required, s -> "LOwner;unrelated()I");
            assert Conflicts.touches(mixin, source, required, s -> "target");
            assert Conflicts.touches(mixin, source, required, s -> s);
            assert Conflicts.touches(mixin, source, required, s -> "*");
            a.values = List.of("method", List.of("unrelated", "target()I"));
            assert Conflicts.touches(mixin, source, required, s -> s);
        }
        hook.visibleAnnotations = List.of(new AnnotationNode("Lorg/spongepowered/asm/mixin/Overwrite;"));
        hook.name = "unrelated";
        hook.desc = "()I";
        assert !Conflicts.touches(mixin, source, required, s -> s);
        hook.name = "target";
        assert Conflicts.touches(mixin, source, required, s -> s);
        hook.name = "unrelated";
        hook.visibleAnnotations = List.of(new AnnotationNode("Lorg/spongepowered/asm/mixin/injection/Opaque;"));
        assert Conflicts.touches(mixin, source, required, s -> s);
        hook.access = ACC_PRIVATE;
        hook.visibleAnnotations = List.of(new AnnotationNode("Lcustom/Opaque;"));
        assert Conflicts.touches(mixin, source, required, s -> s);
        var accessor = new AnnotationNode("Lorg/spongepowered/asm/mixin/gen/Accessor;");
        accessor.values = List.of("value", "name");
        hook.visibleAnnotations = List.of(accessor);
        assert Conflicts.touches(mixin, source, required, s -> "LOwner;value:I");
        assert Conflicts.touches(mixin, source, required, s -> "missing");
        source.fields.add(new FieldNode(ACC_PRIVATE, "other", "I", null, null));
        assert !Conflicts.touches(mixin, source, required, s -> "other");
        hook.name = "<init>";
        hook.visibleAnnotations = null;
        assert Conflicts.touches(mixin, source, Set.of("<init>()V"), s -> s);
        mixin.fields.add(new FieldNode(ACC_PRIVATE, "value", "I", null, null));
        assert Conflicts.touches(mixin, source, required, s -> s);
    }

    private static byte[] encode(ClassNode node) {
        var writer = new ClassWriter(0);
        node.accept(writer);
        return writer.toByteArray();
    }

    private static void headers() {
        var source = owner();
        var input = new Guard.Input("", encode(source));
        var header = input.header();
        assert header == input.header() && header.methods.get(0).instructions.size() == 0;
        var required = Set.of("target()I", "valueI");
        assert !Conflicts.widened(header, source, required);
        source.methods.get(0).access = ACC_PUBLIC | ACC_STATIC;
        assert Conflicts.widened(header, source, required);
        String prefix = "Lorg/spongepowered/asm/mixin/";
        for (String kind : List.of("Shadow", "Mutable", "gen/Accessor", "gen/Invoker", "Overwrite", "injection/Inject")) {
            var mixin = owner();
            var field = mixin.fields.get(0);
            field.visitAnnotation(prefix + "Shadow;", false);
            if (kind.equals("Mutable")) field.visitAnnotation(prefix + "Mutable;", true);
            var hook = mixin.methods.remove(0);
            mixin.methods.clear();
            if (!kind.equals("Shadow") && !kind.equals("Mutable")) {
                mixin.methods.add(hook);
                if (!kind.equals("Overwrite")) hook.name = "hook";
                var annotation = hook.visitAnnotation(prefix + kind + ";", true);
                if (kind.startsWith("gen/")) annotation.visit("value", kind.endsWith("Invoker") ? "target" : "value");
                if (kind.startsWith("injection/")) annotation.visitArray("method").visit(null, "target()I");
            }
            byte[] data = encode(mixin);
            for (boolean legacy : List.of(false, true)) {
                var flags = new ArrayList<Integer>();
                var info = (IMixinInfo) Proxy.newProxyInstance(TestMembers.class.getClassLoader(),
                    new Class<?>[]{IMixinInfo.class}, (proxy, method, args) -> {
                        assert method.getName().equals("getClassNode");
                        int mode = (int) args[0];
                        flags.add(mode);
                        if (legacy && mode != 0) throw new IllegalArgumentException();
                        var node = new ClassNode();
                        new ClassReader(data).accept(node, mode);
                        return node;
                    });
                var parsed = Conflicts.header(info);
                assert flags.equals(legacy ? List.of(Conflicts.HEADERS, 0) : List.of(Conflicts.HEADERS));
                var full = info.getClassNode(0);
                for (var members : List.of(required, Set.of("unrelated()I"))) {
                    boolean conflict = Conflicts.touches(full, source, members, s -> s);
                    assert conflict == (members == required && !kind.equals("Shadow")) : kind;
                    assert conflict == Conflicts.touches(parsed, header, members, s -> s);
                }
            }
        }
    }

    /** Every owner needs itself and one shared class. The first one also relies on a proof. */
    private static Guard guard(byte[] bytes, List<String> owners, String... proven) throws Exception {
        var contract = new ByteArrayOutputStream();
        var hash = MessageDigest.getInstance("SHA-256");
        try (var out = new DataOutputStream(contract)) {
            out.writeUTF("fabric");
            out.writeInt(0);
            out.writeInt(owners.size());
            for (String name : owners) {
                out.writeUTF(name);
                out.writeInt(0);
                out.writeUTF(name);
                out.writeUTF("unused");
                out.writeInt(0);
                out.writeInt(2);
                for (String input : List.of(name, "Owner")) {
                    out.writeUTF(input);
                    out.writeUTF(HexFormat.of().formatHex(hash.digest(bytes)));
                    out.writeInt(0);
                }
                out.writeInt(0);
            }
            out.writeBoolean(proven.length > 0);
            if (proven.length > 0) {
                out.writeUTF(owners.get(0));
                out.writeUTF("region");
                out.writeInt(proven.length);
                for (String name : proven) {
                    out.writeUTF(name);
                    hash.update(bytes);
                }
                out.writeUTF(HexFormat.of().formatHex(hash.digest()));
                out.writeBoolean(false);
            }
        }
        return new Guard(new ByteArrayInputStream(contract.toByteArray()));
    }

    private static void sharedInputs() throws Exception {
        byte[] bytes = encode(owner());
        var guard = guard(bytes, List.of("X", "Y", "Z"));
        var cache = Guard.class.getDeclaredField("shared");
        cache.setAccessible(true);
        var inputs = (Map<?, ?>) cache.get(guard);
        var visited = new ArrayList<ClassVisitor>();
        guard.widen(Set.of("Owner"), visitor -> { visited.add(visitor); return visitor; });
        serving(bytes, "Owner", () -> {
            var target = owner();
            target.name = "X";
            assert !guard.apply(target);
            var first = inputs.get("Owner");
            assert first != null && visited.size() == 1;
            target.name = "Y";
            assert !guard.apply(target);
            assert inputs.get("Owner") == first && visited.size() == 2;
            bytes[bytes.length - 1] ^= 1;
            target.name = "Z";
            assert !guard.apply(target);
            assert visited.size() == 2 && inputs.isEmpty();
        });
    }

    // A mod that reaches one class of a proof ends it before the game starts. Different classes end it later.
    private static void proofs(Path folder) throws Exception {
        byte[] bytes = encode(owner());
        var field = axial.runtime.Startup.class.getDeclaredField("checks");
        field.setAccessible(true);
        var checks = (Map<?, ?>) field.get(null);
        var rule = folder.resolve("access.cfg");
        Files.writeString(rule, "public Owner target()I\n");
        for (int change = 0; change < 4; change++) {
            var guard = guard(bytes, List.of("X"), "Owner", "Library");
            if (change == 0) guard.mixins(Set.of("Owner"));
            if (change == 1) guard.widen(Set.of("Owner"), visitor -> visitor);
            if (change == 2) try (var source = Files.newInputStream(rule)) {
                guard.access(source, false);
            }
            if (change == 3) guard.transformer("Owner"::equals);
            guard.prove("X");
            assert guard.proofs.get(0).refusal.endsWith("Owner") && checks.isEmpty() : change;
        }
        var proof = guard(bytes, List.of("X"), "Library", "Owner").proofs.get(0);
        for (int change = 0; change < 2; change++) {
            byte[] live = bytes.clone();
            live[live.length - 1] ^= change;
            boolean unchanged = change == 0;
            serving(live, "Owner|Library", () -> { assert proof.holds(Thread.currentThread().getContextClassLoader()) == unchanged; });
        }
    }

    private interface Action { void run() throws Exception; }

    private static void serving(byte[] bytes, String names, Action action) throws Exception {
        var thread = Thread.currentThread();
        var loader = thread.getContextClassLoader();
        try {
            thread.setContextClassLoader(new ClassLoader() {
                public InputStream getResourceAsStream(String resource) {
                    assert resource.matches("(" + names + ").class");
                    return new ByteArrayInputStream(bytes);
                }
            });
            action.run();
        } finally {
            thread.setContextClassLoader(loader);
        }
    }

    private static final Map<String, int[][]> CALL = Map.of("load(I)I", new int[][]{{0, 0, 1}, {2, 5, 4}});

    /** A method that computes something and then makes one library call. A compiled copy starts elsewhere and wraps the call. */
    private static ClassNode caller(boolean compiled) {
        var node = owner();
        var code = node.visitMethod(ACC_STATIC, "load", "(I)I", null, null);
        if (compiled) code.visitMethodInsn(INVOKESTATIC, "axial/runtime/Start", "begin", "()V", false);
        code.visitMethodInsn(INVOKESTATIC, "Owner", "unrelated", "()I", false);
        code.visitInsn(POP);
        code.visitVarInsn(ILOAD, 0);
        code.visitInsn(ICONST_2);
        if (compiled) code.visitLdcInsn(new Handle(H_INVOKESTATIC, "Owner", "helper", "()I", false));
        code.visitMethodInsn(INVOKESTATIC, compiled ? "axial/runtime/Library" : "Library", "load",
            compiled ? "(IILjava/lang/invoke/MethodHandle;)I" : "(II)I", false);
        code.visitInsn(IRETURN);
        code.visitMaxs(compiled ? 3 : 2, 1);
        return node;
    }

    private static List<String> calls(MethodNode method) {
        return Arrays.stream(method.instructions.toArray()).filter(MethodInsnNode.class::isInstance)
            .map(call -> ((MethodInsnNode) call).owner + "." + ((MethodInsnNode) call).name).toList();
    }

    private static void moved() {
        var hook = new MethodInsnNode(INVOKESTATIC, "Mod", "hook", "()V", false);
        String start = "axial/runtime/Start.begin", load = "axial/runtime/Library.load";
        // Real instructions: call unrelated, pop, iload 0, iconst 2, call load, return.
        for (int at : new int[]{0, 1, 2, 5}) {
            var live = caller(false);
            var code = live.methods.get(3).instructions;
            code.insertBefore(code.get(at), hook.clone(null));
            change(live, 2, ICONST_2);
            assert Members.merge(live, caller(false), caller(true), CALL) == null : at;
            var expected = new ArrayList<>(List.of(start, "Owner.unrelated", load));
            expected.add(at == 0 ? 1 : at == 5 ? 3 : 2, "Mod.hook");
            assert calls(live.methods.get(3)).equals(expected) : calls(live.methods.get(3));
            assert live.methods.get(3).maxStack >= 3;
        }
        // A new value for a variable only matters to code that did not read it before.
        for (boolean reads : new boolean[]{false, true}) {
            var live = caller(false);
            live.methods.get(3).instructions.insert(new VarInsnNode(ISTORE, 0));
            live.methods.get(3).instructions.insert(new InsnNode(ICONST_1));
            var compiled = caller(true);
            if (reads) compiled.methods.get(3).instructions.insert(new InsnNode(POP));
            if (reads) compiled.methods.get(3).instructions.insert(new VarInsnNode(ILOAD, 0));
            var spans = Map.of("load(I)I", new int[][]{{0, 0, reads ? 3 : 1}, {2, 5, 4}});
            assert Objects.equals(Members.merge(live, caller(false), compiled, spans), reads ? "modified-call:load" : null);
        }
        var conflicts = new ArrayList<java.util.function.Consumer<MethodNode>>();
        // Redirect, remove, change an argument, wrap an argument.
        conflicts.add(m -> ((MethodInsnNode) m.instructions.get(4)).owner = "Mod");
        conflicts.add(m -> m.instructions.set(m.instructions.get(4), new InsnNode(IADD)));
        conflicts.add(m -> m.instructions.set(m.instructions.get(3), new InsnNode(ICONST_3)));
        conflicts.add(m -> m.instructions.insertBefore(m.instructions.get(4), new MethodInsnNode(INVOKESTATIC, "Mod", "limit", "(I)I", false)));
        // The same call twice leaves no unique place. A handler range must not split the replaced code.
        conflicts.add(m -> {
            var first = m.instructions.get(2);
            for (var node : new AbstractInsnNode[]{new VarInsnNode(ILOAD, 0), new InsnNode(ICONST_2), m.instructions.get(4).clone(null), new InsnNode(POP)})
                m.instructions.insertBefore(first, node);
        });
        conflicts.add(m -> {
            var from = new LabelNode();
            var handler = new LabelNode();
            m.instructions.insertBefore(m.instructions.get(4), from);
            m.instructions.add(handler);
            m.instructions.add(new InsnNode(ATHROW));
            m.tryCatchBlocks.add(new TryCatchBlockNode(from, handler, handler, null));
        });
        for (var conflict : conflicts) {
            var live = caller(false);
            conflict.accept(live.methods.get(3));
            var before = live.methods.get(3).instructions.toArray();
            assert "modified-call:load".equals(Members.merge(live, caller(false), caller(true), CALL)) : conflicts.indexOf(conflict);
            assert Arrays.equals(before, live.methods.get(3).instructions.toArray());
        }
        // New code refers to the helper method, so that one must be the original.
        var live = caller(false);
        change(live, 1, ICONST_1);
        assert "modified-method:helper".equals(Members.merge(live, caller(false), caller(true), CALL));
        // A call that the change only repeats may reach a method that a mod changed.
        live = starter(false);
        change(live, 2, ICONST_1);
        assert Members.merge(live, starter(false), starter(true), Map.of("start()V", new int[][]{{0, 1, 2}})) == null;
        assert calls(live.methods.get(3)).equals(List.of("axial/runtime/Startup.bridge", "Owner.unrelated"));
    }

    /** A method that starts with a call here. A compiled copy starts something else first. */
    private static ClassNode starter(boolean compiled) {
        var node = owner();
        var code = node.visitMethod(ACC_STATIC, "start", "()V", null, null);
        if (compiled) code.visitMethodInsn(INVOKESTATIC, "axial/runtime/Startup", "bridge", "()V", false);
        code.visitMethodInsn(INVOKESTATIC, "Owner", "unrelated", "()I", false);
        code.visitInsn(POP);
        code.visitInsn(RETURN);
        code.visitMaxs(1, 0);
        return node;
    }

    /** A method that reads the field, or asks for its value once an edit no longer keeps it there. */
    private static ClassNode reader(boolean compiled) {
        var node = owner();
        var field = node.fields.get(0);
        var code = node.visitMethod(ACC_STATIC, "read", "(LOwner;)V", null, null);
        code.visitVarInsn(ALOAD, 0);
        if (compiled) code.visitMethodInsn(INVOKESTATIC, "axial/runtime/Values", "find", "(Ljava/lang/Object;)V", false);
        else {
            code.visitFieldInsn((field.access & ACC_STATIC) != 0 ? GETSTATIC : GETFIELD, "Owner", field.name, field.desc);
            code.visitInsn(POP);
        }
        code.visitInsn(RETURN);
        code.visitMaxs(1, 1);
        return node;
    }

    // Nobody keeps the field up to date any more, so no mod may look at it.
    private static void abandoned() {
        assert Members.merge(reader(false), reader(false), reader(true), Map.of()) == null;
        for (int use = 0; use < 2; use++) {
            var live = reader(false);
            var field = live.fields.get(0);
            if (use == 0) field.access = ACC_PUBLIC | field.access & ACC_STATIC;
            else {
                var other = reader(false).methods.get(3);
                other.name = "mod";
                live.methods.add(other);
            }
            assert ("used-field:" + field.name).equals(Members.merge(live, reader(false), reader(true), Map.of())) : use;
        }
    }

    public static void run(Path folder) throws Exception {
        moved();
        abandoned();
        conflicts();
        headers();
        sharedInputs();
        proofs(folder);
        var candidate = owner();
        change(candidate, 0, ICONST_1);
        candidate.visitField(ACC_PRIVATE | ACC_SYNTHETIC, "axial$test", "I", null, null);
        var live = owner();
        live.fields.get(0).access = ACC_PUBLIC;
        live.methods.get(0).access = ACC_PUBLIC | ACC_STATIC;
        change(live, 2, ICONST_2);
        assert Members.merge(live, owner(), candidate, Map.of()) == null;
        assert live.fields.size() == 2 && live.fields.get(0).access == ACC_PUBLIC;
        assert live.methods.get(0).access == (ACC_PUBLIC | ACC_STATIC);
        assert live.methods.get(0).instructions.getFirst().getOpcode() == ICONST_1;
        assert live.methods.get(2).instructions.getFirst().getOpcode() == ICONST_2;
        for (int conflict = 0; conflict < 4; conflict++) {
            var disputed = owner();
            if (conflict < 2) change(disputed, conflict, ICONST_3);
            if (conflict == 2) disputed.fields.get(0).desc = "J";
            if (conflict == 3) disputed.visitField(ACC_PRIVATE, "axial$test", "I", null, null);
            var original = disputed.methods.get(0).instructions;
            assert Members.merge(disputed, owner(), candidate, Map.of()) != null;
            assert disputed.methods.get(0).instructions == original;
            assert disputed.fields.size() == (conflict == 3 ? 2 : 1);
        }
    }
}
