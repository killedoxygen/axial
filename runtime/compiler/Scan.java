package axial;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** The scanner that looks for annotations in every class of every mod. It takes what the run that linked them kept. */
final class Scan {
    static final String HELPER = "AxialScans";
    private static final String FIND = "(Ljava/util/function/Consumer;)V", OPEN = "(Ljava/nio/file/Path;[Ljava/nio/file/OpenOption;)Ljava/io/InputStream;";

    private Scan() {}

    /** Null for a scanner with another shape, which stays as it is. */
    static byte[] edit(byte[] scanner, String helper) {
        var type = new ClassNode();
        new ClassReader(scanner).accept(type, 0);
        int finds = 0, opens = 0;
        for (var method : type.methods) for (var node : method.instructions) {
            if (!(node instanceof MethodInsnNode call)) continue;
            if (call.name.equals("scanFile") && call.desc.equals(FIND)) {
                finds++;
                call.setOpcode(INVOKESTATIC);
                call.name = "scan";
                call.desc = FIND.replace("(", "(Ljava/lang/Object;");
            } else if (call.owner.equals("java/nio/file/Files") && call.name.equals("newInputStream") && call.desc.equals(OPEN)) {
                opens++;
                call.name = "open";
            } else continue;
            call.owner = helper;
            call.itf = false;
        }
        if (finds != 1 || opens != 1) return null;
        var writer = new ClassWriter(0);
        type.accept(writer);
        return writer.toByteArray();
    }
}
