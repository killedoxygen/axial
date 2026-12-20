package axial;

import java.nio.file.*;
import org.objectweb.asm.*;
import static org.objectweb.asm.Opcodes.*;

/** Emit ordinary Java 8 calls into a new Drawing subclass. Game bytecode stays untouched. */
final class Canvas {
    static void emit(Target.Screen screen, Path classes) throws Exception {
        String context = screen.graphics, owner = screen.owner, font = screen.font;
        boolean pose = screen.family.equals("pose") || screen.family.equals("pose-static");
        boolean direct = !screen.classic && !pose;
        boolean staticText = screen.family.equals("pose-static");
        boolean width = screen.family.equals("graphics-int");
        if (direct && !screen.cursor && !width && !screen.family.equals("graphics"))
            throw new IllegalArgumentException("Unknown drawing API " + screen.family);
        if (direct != context.equals(owner)) throw new IllegalArgumentException("Wrong drawing owner");
        String prefix = pose ? "L" + context + ";" : "";
        String name = screen.adapter().replace('.', '/');
        var type = new ClassWriter(ClassWriter.COMPUTE_MAXS);
        type.visit(V1_8, ACC_FINAL | ACC_SUPER, name, null, "axial/Drawing", null);

        var init = type.visitMethod(0, "<init>", "()V", null, null);
        init.visitCode();
        init.visitVarInsn(ALOAD, 0);
        init.visitMethodInsn(INVOKESPECIAL, "axial/Drawing", "<init>", "()V", false);
        finish(init);

        var fill = type.visitMethod(ACC_PUBLIC, "fill", "(IIIII)V", null, null);
        fill.visitCode();
        if (pose || direct) field(fill, "graphics", context);
        for (int i = 1; i <= 5; i++) fill.visitVarInsn(ILOAD, i);
        fill.visitMethodInsn(direct ? INVOKEVIRTUAL : INVOKESTATIC, owner, screen.fill,
            "(" + prefix + "IIIII)V", false);
        finish(fill);

        var text = type.visitMethod(ACC_PUBLIC, "text", "(Ljava/lang/String;III)V", null, null);
        text.visitCode();
        if (!staticText && !direct) field(text, "screen", owner);
        if (pose || direct) field(text, "graphics", context);
        field(text, "font", font);
        text.visitVarInsn(ALOAD, 1);
        for (int i = 2; i <= 4; i++) text.visitVarInsn(ILOAD, i);
        if (direct) text.visitInsn(ICONST_0);
        String desc = "(" + prefix + "L" + font + ";Ljava/lang/String;III" + (direct ? "Z" : "") + (width ? ")I" : ")V");
        text.visitMethodInsn(staticText ? INVOKESTATIC : INVOKEVIRTUAL, owner, screen.text, desc, false);
        if (width) text.visitInsn(POP);
        finish(text);

        type.visitEnd();
        var path = classes.resolve(name + ".class");
        byte[] bytes = type.toByteArray();
        if (!Files.exists(path)) Files.write(path, bytes);
        else if (!java.util.Arrays.equals(bytes, Files.readAllBytes(path)))
            throw new IllegalArgumentException("Conflicting drawing signatures for " + owner);
    }

    private static void field(MethodVisitor out, String name, String type) {
        out.visitVarInsn(ALOAD, 0);
        out.visitFieldInsn(GETFIELD, "axial/Drawing", name, "Ljava/lang/Object;");
        out.visitTypeInsn(CHECKCAST, type);
    }

    private static void finish(MethodVisitor out) {
        out.visitInsn(RETURN);
        out.visitMaxs(0, 0);
        out.visitEnd();
    }
}
