package axial;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * Forge for 1.6.2 to 1.7.10 reloads the sounds once more after it loaded the mods. The faster a game starts, the more
 * often its first sound system is still opening then. The second one failed on the open device, and the game stayed
 * silent until another reload. Now it shares that device.
 */
final class Sound {
    static final String LIBRARY = "paulscode/sound/libraries/LibraryLWJGLOpenAL";
    private static final String DEVICE = "org/lwjgl/openal/AL", OPEN = "axial$open";

    private Sound() {}

    /** A library with another shape stays as it is. */
    static byte[] share(byte[] library) {
        var type = new ClassNode();
        new ClassReader(library).accept(type, 0);
        MethodInsnNode only = null;
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.owner.equals(DEVICE) && call.name.equals("create")) {
                if (only != null || call.getOpcode() != INVOKESTATIC || !call.desc.equals("()V")) return library;
                only = call;
            }
        if (only == null) return library;
        only.owner = type.name;
        only.name = OPEN;
        // The other system waits here until the device is open.
        var open = type.visitMethod(ACC_PRIVATE | ACC_STATIC | ACC_SYNCHRONIZED | ACC_SYNTHETIC, OPEN, "()V", null, new String[]{"org/lwjgl/LWJGLException"});
        var opened = new Label();
        open.visitMethodInsn(INVOKESTATIC, DEVICE, "isCreated", "()Z", false);
        open.visitJumpInsn(IFNE, opened);
        open.visitMethodInsn(INVOKESTATIC, DEVICE, "create", "()V", false);
        open.visitLabel(opened);
        if (type.version > V1_5) open.visitFrame(F_SAME, 0, null, 0, null);
        open.visitInsn(RETURN);
        var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
        type.accept(writer);
        return writer.toByteArray();
    }
}
