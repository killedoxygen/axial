import java.io.*;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.ClassRemapper;
import org.objectweb.asm.commons.SimpleRemapper;

/** Runs one step of Axial's compiler again and says where it gives up, and which of the recorded classes ASM cannot take. */
public class Trace {
    public static void main(String[] args) throws Throwable {
        var out = System.err;
        Method step = Class.forName("axial.Compiler").getDeclaredMethod("process", String[].class);
        step.setAccessible(true);
        try { step.invoke(null, (Object) args); out.println("TRACE no failure"); }
        catch (InvocationTargetException e) { out.println("TRACE failure"); e.getCause().printStackTrace(out); }
        Method named = Class.forName("axial.Facts").getDeclaredMethod("named", ClassReader.class);
        named.setAccessible(true);
        try (var in = new DataInputStream(new BufferedInputStream(Files.newInputStream(Path.of(args[1])), 1 << 20))) {
            int count = 0;
            for (int length; (length = in.readUnsignedShort()) != 0; count++) {
                String name = new String(in.readNBytes(length), StandardCharsets.ISO_8859_1);
                int kind = in.readByte(); in.readUnsignedShort();
                byte[] bytes = in.readNBytes(in.readInt());
                if ((kind & 8) != 0) in.readNBytes(in.readInt());
                String at = "read";
                try {
                    var reader = new ClassReader(bytes);
                    at = "visit"; reader.accept(new ClassVisitor(Opcodes.ASM9) {
                        @Override public MethodVisitor visitMethod(int a, String m, String d, String s, String[] t) { return new MethodVisitor(Opcodes.ASM9) {}; }
                    }, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
                    at = "rename"; var writer = new ClassWriter(0); reader.accept(new ClassRemapper(writer, new SimpleRemapper(Opcodes.ASM9, Map.of("a/B", "a/C"))), 0); writer.toByteArray();
                    at = "names"; named.invoke(null, reader);
                } catch (Throwable e) {
                    Throwable cause = e instanceof InvocationTargetException i ? i.getCause() : e;
                    out.println("TRACE class " + name + " version " + ((bytes[6] & 255) << 8 | bytes[7] & 255) + " at " + at + ": " + cause);
                    var stack = cause.getStackTrace(); for (int i = 0; i < Math.min(6, stack.length); i++) out.println("    at " + stack[i]);
                }
            }
            out.println("TRACE classes " + count);
        }
    }
}
