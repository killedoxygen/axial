package axial;

import java.io.IOException;
import java.util.*;
import java.util.function.Predicate;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.objectweb.asm.tree.analysis.*;
import org.objectweb.asm.util.CheckClassAdapter;

import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** The single writer for edited classes. Methods without an edit keep their original bytes. */
final class Emitter {
    static byte[] emit(Program program, byte[] original, ClassNode edited) {
        try {
            var changed = new HashSet<String>();
            byte[] bytes = write(program, original, edited, changed);
            // Installed code can rely on loader types that a request does not list. An edit
            // may repeat such a relation, but it cannot introduce one.
            var unproven = verify(program, bytes, changed::contains);
            if (!unproven.isEmpty()) unproven.removeAll(verify(program, original, method -> true));
            if (!unproven.isEmpty()) throw new Refused(Reason.MISSING_CLASS, unproven.iterator().next());
            return bytes;
        } catch (Refused refusal) {
            throw refusal;
        } catch (AnalyzerException | RuntimeException invalid) {
            throw new Refused(Reason.UNVERIFIED, edited.name);
        }
    }

    private static byte[] write(Program program, byte[] original, ClassNode edited, Set<String> changed) {
        var reader = new ClassReader(original);
        // Old verifiers infer types and still accept subroutines, which have no stack map form.
        boolean frames = reader.readUnsignedShort(6) >= V1_6;
        var writer = new ClassWriter(reader, frames ? ClassWriter.COMPUTE_FRAMES : ClassWriter.COMPUTE_MAXS) {
            @Override protected String getCommonSuperClass(String a, String b) { return program.common(a, b); }
        };
        var before = new ClassNode();
        reader.accept(before, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        var installed = new HashMap<String, MethodNode>();
        for (var method : before.methods) installed.put(method.name + method.desc, method);
        var methods = new LinkedHashMap<String, MethodNode>();
        for (var method : edited.methods)
            if (methods.put(method.name + method.desc, method) != null) throw new IllegalArgumentException("DUPLICATE_MEMBER");
        reader.accept(new ClassVisitor(ASM9, writer) {
            @Override public FieldVisitor visitField(int access, String name, String desc, String signature, Object value) {
                return null;
            }

            @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] thrown) {
                var method = methods.remove(name + desc);
                if (method != null && equal(installed.get(name + desc), method))
                    return super.visitMethod(access, name, desc, signature, thrown);
                if (method != null) write(method);
                return null;
            }

            @Override public void visitEnd() {
                for (var field : edited.fields) field.accept(cv);
                methods.values().forEach(this::write);
                super.visitEnd();
            }

            private void write(MethodNode method) {
                changed.add(method.name + method.desc);
                method.accept(cv);
            }
        }, 0);
        return writer.toByteArray();
    }

    static boolean equal(MethodNode a, MethodNode b) { return Arrays.equals(body(a), body(b)); }

    // A private constant pool makes equal code byte-identical. Debug data and frames follow from the code.
    private static byte[] body(MethodNode method) {
        var writer = new ClassWriter(0);
        writer.visit(V21, 0, "Body", null, null, null);
        var code = new MethodNode(0, method.name, method.desc, null, null);
        code.instructions = method.instructions;
        code.tryCatchBlocks = method.tryCatchBlocks;
        code.accept(new MethodVisitor(ASM9, writer.visitMethod(0, method.name, method.desc, null, null)) {
            @Override public void visitLineNumber(int line, Label start) {}
            @Override public void visitFrame(int type, int locals, Object[] local, int stack, Object[] values) {}
            @Override public void visitMaxs(int stack, int locals) { super.visitMaxs(0, 0); }
        });
        code.instructions.resetLabels();
        return writer.toByteArray();
    }

    /**
     * Check the structure of a class and the types in the selected methods without defining it.
     * The result holds every assignment that involves a type outside the program.
     */
    static Set<String> verify(Program program, byte[] bytes, Predicate<String> methods) throws AnalyzerException {
        var unproven = new TreeSet<String>();
        var type = new ClassNode();
        new ClassReader(bytes).accept(new CheckClassAdapter(type, false), 0);
        var parent = type.superName == null ? null : Type.getObjectType(type.superName);
        var types = new SimpleVerifier(ASM9, Type.getObjectType(type.name), parent,
                type.interfaces.stream().map(Type::getObjectType).toList(), (type.access & ACC_INTERFACE) != 0) {
            @Override protected boolean isInterface(Type name) { return program.type(name.getInternalName()).isInterface(); }
            @Override protected Type getSuperClass(Type name) {
                String next = program.type(name.getInternalName()).parent();
                return next == null ? null : Type.getObjectType(next);
            }
            @Override protected boolean isAssignableFrom(Type target, Type source) {
                try {
                    return program.assignable(target.getInternalName(), source.getInternalName());
                } catch (Refused missing) {
                    unproven.add(source.getInternalName() + " -> " + target.getInternalName());
                    return true;
                }
            }
            // Interface targets already match above, so a failed match never depends on a loaded class.
            @Override protected Class<?> getClass(Type name) { return Object.class; }
        };
        for (var method : type.methods) {
            if (!methods.test(method.name + method.desc)) continue;
            new Analyzer<>(types).analyze(type.name, method);
            if (type.name.startsWith("axial/runtime/")) continue;
            for (var insn : method.instructions)
                if (insn instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && call.owner.startsWith("axial/runtime/"))
                    verifyHelper(call);
        }
        return unproven;
    }

    // Frame verification checks the descriptor on the call, but the JVM resolves the method on first use.
    private static void verifyHelper(MethodInsnNode call) {
        var owner = new ClassNode();
        try (var source = Emitter.class.getResourceAsStream("/" + call.owner + ".class")) {
            if (source != null) new ClassReader(source).accept(owner, ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG);
        } catch (IOException invalid) {
            throw new Refused(Reason.UNVERIFIED, call.owner);
        }
        int required = ACC_PUBLIC | ACC_STATIC;
        for (var method : owner.methods)
            if ((method.access & required) == required && method.name.equals(call.name) && method.desc.equals(call.desc)) return;
        throw new Refused(Reason.UNVERIFIED, call.owner + "." + call.name + call.desc);
    }
}
