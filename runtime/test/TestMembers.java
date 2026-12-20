package axial.link;

import org.objectweb.asm.tree.*;
import java.util.*;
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

    public static void run() {
        conflicts();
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
