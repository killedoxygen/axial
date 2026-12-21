package axial;

import java.io.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;

/** Compile a complete method against the declaring class's private API. */
final class LegacyTemplate {
    static void bind(ClassNode owner, MethodNode target, String template, Map<String, String> types) {
        String source = "schema/" + template;
        var mapping = new Remapper(ASM9) {
            @Override public String map(String name) {
                if (name.equals(source)) return owner.name;
                if (!name.startsWith("schema/")) return name;
                return Objects.requireNonNull(types.get(name.substring(7)), name);
            }
        };
        var code = new ClassNode();
        try (var input = LegacyTemplate.class.getResourceAsStream("/templates/" + source + ".class")) {
            new ClassReader(input).accept(new ClassRemapper(code, mapping), ClassReader.SKIP_DEBUG);
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        for (var body : code.methods) {
            if ((body.access & ACC_STATIC) != 0 && body.name.equals(target.name) && body.desc.equals(target.desc)) {
                target.instructions = body.instructions;
                target.tryCatchBlocks = body.tryCatchBlocks;
                target.maxLocals = body.maxLocals;
                target.maxStack = body.maxStack;
                return;
            }
        }
        throw new Contracts.Refused(Contracts.Reason.DESCRIPTOR, target.name);
    }
}
