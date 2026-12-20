package axial.link;

import java.io.*;
import java.lang.reflect.Proxy;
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

    private static void sharedInputs() throws Exception {
        byte[] bytes = encode(owner());
        var contract = new ByteArrayOutputStream();
        try (var out = new DataOutputStream(contract)) {
            out.writeUTF("fabric");
            out.writeInt(0);
            out.writeInt(3);
            for (String name : List.of("X", "Y", "Z")) {
                out.writeUTF(name);
                out.writeInt(0);
                out.writeInt(1);
                out.writeUTF(name);
                out.writeUTF("unused");
                out.writeInt(2);
                for (String input : List.of(name, "Owner")) {
                    out.writeUTF(input);
                    out.writeUTF(HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes)));
                    out.writeInt(0);
                }
                out.writeInt(0);
            }
        }
        var guard = new Guard(new ByteArrayInputStream(contract.toByteArray()));
        var cache = Guard.class.getDeclaredField("shared");
        cache.setAccessible(true);
        var inputs = (Map<?, ?>) cache.get(guard);
        var thread = Thread.currentThread();
        var loader = thread.getContextClassLoader();
        var visited = new ArrayList<ClassVisitor>();
        guard.widen(Set.of("Owner"), visitor -> { visited.add(visitor); return visitor; });
        try {
            thread.setContextClassLoader(new ClassLoader() {
                public InputStream getResourceAsStream(String resource) {
                    assert resource.equals("Owner.class");
                    return new ByteArrayInputStream(bytes);
                }
            });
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
        } finally {
            thread.setContextClassLoader(loader);
        }
    }

    public static void run() throws Exception {
        conflicts();
        headers();
        sharedInputs();
        var candidate = owner();
        change(candidate, 0, ICONST_1);
        candidate.visitField(ACC_PRIVATE | ACC_SYNTHETIC, "axial$test", "I", null, null);
        var live = owner();
        live.fields.get(0).access = ACC_PUBLIC;
        live.methods.get(0).access = ACC_PUBLIC | ACC_STATIC;
        change(live, 2, ICONST_2);
        assert Members.merge(live, owner(), candidate) == null;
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
            assert Members.merge(disputed, owner(), candidate) != null;
            assert disputed.methods.get(0).instructions == original;
            assert disputed.fields.size() == (conflict == 3 ? 2 : 1);
        }
    }
}
