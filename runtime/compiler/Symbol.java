package axial;

import org.objectweb.asm.tree.*;

/** A field or method of one class. */
record Symbol(String owner, String name, String descriptor) {
    /** The member that an instruction uses. */
    static Symbol of(AbstractInsnNode node) {
        if (node instanceof MethodInsnNode call) return new Symbol(call.owner, call.name, call.desc);
        var field = (FieldInsnNode) node;
        return new Symbol(field.owner, field.name, field.desc);
    }
}
