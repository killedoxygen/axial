package axial.load;

import org.objectweb.asm.*;

import static org.objectweb.asm.Opcodes.ASM9;

/** A class with nothing but its name, its parents and the annotations of itself and its members. */
final class Outline extends ClassVisitor {
    private Outline(ClassWriter to) { super(ASM9, to); }

    static byte[] of(byte[] type) {
        ClassWriter to = new ClassWriter(0);
        try {
            new ClassReader(type).accept(new Outline(to), ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        } catch (RuntimeException unreadable) {
            // The scanner gets it as it is and reports it.
            return type;
        }
        return to.toByteArray();
    }

    @Override public void visit(int version, int access, String name, String signature, String parent, String[] interfaces) {
        super.visit(version, access, name, null, parent, interfaces);
    }

    @Override public FieldVisitor visitField(int access, String name, String desc, String signature, Object value) {
        return new FieldVisitor(ASM9) {
            @Override public AnnotationVisitor visitAnnotation(String type, boolean visible) {
                if (fv == null) fv = cv.visitField(access, name, desc, null, null);
                return super.visitAnnotation(type, visible);
            }
        };
    }

    @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] thrown) {
        return new MethodVisitor(ASM9) {
            @Override public AnnotationVisitor visitAnnotation(String type, boolean visible) {
                if (mv == null) mv = cv.visitMethod(access, name, desc, null, null);
                return super.visitAnnotation(type, visible);
            }
        };
    }

    @Override public ModuleVisitor visitModule(String name, int access, String version) { return null; }
    @Override public void visitNestHost(String host) {}
    @Override public void visitNestMember(String member) {}
    @Override public void visitPermittedSubclass(String type) {}
    @Override public void visitOuterClass(String owner, String name, String desc) {}
    @Override public void visitInnerClass(String name, String outer, String inner, int access) {}
    @Override public RecordComponentVisitor visitRecordComponent(String name, String desc, String signature) { return null; }
    @Override public AnnotationVisitor visitTypeAnnotation(int reference, TypePath path, String type, boolean visible) { return null; }
    @Override public void visitAttribute(Attribute attribute) {}
}
