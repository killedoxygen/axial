import static org.objectweb.asm.Opcodes.*;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.jar.JarFile;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.MethodVisitor;

/** Puts back the two members of LWJGL 3.1.2 that 17w43a to 1.13-pre3 call and 3.3.1 changed. */
class Members {
    public static void main(String[] args) throws IOException {
        Path output = Paths.get(args[2]);
        add(args[0], "org/lwjgl/system/MemoryUtil", output, "memCopy", "(JJI)V", method -> {
            method.visitVarInsn(LLOAD, 0);
            method.visitVarInsn(LLOAD, 2);
            method.visitVarInsn(ILOAD, 4);
            method.visitInsn(I2L);
            method.visitMethodInsn(INVOKESTATIC, "org/lwjgl/system/MemoryUtil", "memCopy", "(JJJ)V", false);
            method.visitInsn(RETURN);
        });
        add(args[1], "org/lwjgl/glfw/GLFW", output, "glfwGetError", "()I", method -> {
            method.visitInsn(ACONST_NULL);
            method.visitMethodInsn(
                    INVOKESTATIC, "org/lwjgl/glfw/GLFW", "glfwGetError", "(Lorg/lwjgl/PointerBuffer;)I", false);
            method.visitInsn(IRETURN);
        });
    }

    interface Body {
        void write(MethodVisitor method);
    }

    static void add(String jar, String owner, Path output, String name, String descriptor, Body body)
            throws IOException {
        try (JarFile file = new JarFile(jar)) {
            ClassReader reader = new ClassReader(file.getInputStream(file.getEntry(owner + ".class")));
            ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
            reader.accept(writer, 0);
            MethodVisitor method = writer.visitMethod(ACC_PUBLIC | ACC_STATIC, name, descriptor, null, null);
            method.visitCode();
            body.write(method);
            method.visitMaxs(0, 0);
            method.visitEnd();
            Path target = output.resolve(owner + ".class");
            Files.createDirectories(target.getParent());
            Files.write(target, writer.toByteArray());
        }
    }
}
