package axial;

import java.io.IOException;
import java.util.*;
import java.util.regex.Pattern;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;

/** Resolve drawing from the two pinned screens and their shared API. */
record Screens(String binding, int returns) {
    private static final Pattern RENDER = Pattern.compile("\\(L([^;]+);(IIF)?\\)V");

    private static <T> T unique(String role, List<T> matches) {
        if (matches.size() != 1)
            throw new IllegalArgumentException("Expected one " + role + ", found " + matches.size());
        return matches.getFirst();
    }

    private static boolean declares(ClassNode owner, String name, String desc) {
        return owner.methods.stream().anyMatch(m -> m.name.equals(name) && m.desc.equals(desc)
            && (m.access & (ACC_STATIC | ACC_SYNTHETIC)) == 0);
    }

    private static boolean implementsMethod(Client client, ClassNode type, MethodNode method) throws IOException {
        for (String name : type.interfaces) {
            var parent = client.read(name);
            if (declares(parent, method.name, method.desc) || implementsMethod(client, parent, method)) return true;
        }
        return !type.superName.equals("java/lang/Object")
            && implementsMethod(client, client.read(type.superName), method);
    }

    private static MethodNode render(Client client, ClassNode title, ClassNode pause, ClassNode base) throws IOException {
        var common = new ArrayList<MethodNode>();
        for (var m : title.methods) {
            if ((m.access & (ACC_STATIC | ACC_SYNTHETIC)) != 0 || m.name.startsWith("<")
                || !declares(pause, m.name, m.desc)) continue;
            var context = RENDER.matcher(m.desc);
            if (m.desc.equals("(IIF)V") || context.matches() && (context.group(2) != null
                || declares(client.read(context.group(1)), "mouseX", "()I"))) common.add(m);
        }
        if (common.size() <= 1) return unique("render method", common);
        // Background extraction can have the same descriptor as the screen callback.
        var callbacks = new ArrayList<MethodNode>();
        for (var m : common) if (implementsMethod(client, base, m)) callbacks.add(m);
        return unique("screen callback", callbacks);
    }

    private static boolean calls(MethodNode method, String descriptor) {
        for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.desc.equals(descriptor)) return true;
        return false;
    }

    static Screens resolve(Client client, ClassNode title, ClassNode pause, boolean wrapper) throws IOException {
        if (!title.superName.equals(pause.superName)) throw new IllegalArgumentException("Different screen bases");
        var base = client.read(title.superName);
        var render = render(client, title, pause, base);
        boolean classic = render.desc.equals("(IIF)V");
        String context = classic ? "-" : Type.getArgumentTypes(render.desc)[0].getInternalName();
        var graphics = classic ? null : client.read(context);
        boolean direct = graphics != null && graphics.methods.stream().anyMatch(m -> m.desc.equals("(IIIII)V"));
        boolean cursor = render.desc.endsWith(";)V");
        if (cursor && (!direct || !declares(graphics, "mouseY", "()I")))
            throw new IllegalArgumentException("Unsupported cursor API");

        boolean pose = !classic && !direct;
        String prefix = pose ? "L" + context + ";" : "";
        var owner = direct ? graphics : base;
        while (!direct && !owner.superName.equals("java/lang/Object")) owner = client.read(owner.superName);
        // Outlines delegate to fill. Aligned text measures the string first.
        String box = "(" + prefix + "IIIII)V";
        var fill = unique("rectangle", owner.methods.stream()
            .filter(m -> m.desc.equals(box) && !calls(m, box)).toList());
        var label = Pattern.compile("\\(" + Pattern.quote(prefix) + "L([^;]+);Ljava/lang/String;III"
            + (direct ? "Z" : "") + "\\)[VI]");
        var text = unique("text method", owner.methods.stream().filter(m -> label.matcher(m.desc).matches())
            .filter(m -> !calls(m, "(Ljava/lang/String;)I")).toList());
        boolean staticText = (text.access & ACC_STATIC) != 0;
        boolean width = text.desc.endsWith(")I");
        if ((staticText && !pose) || (width && (!direct || cursor)) || (text.access & ACC_PUBLIC) == 0
            || (!wrapper && ((fill.access & ACC_PUBLIC) == 0 || ((fill.access & ACC_STATIC) != 0) == direct)))
            throw new IllegalArgumentException("Unexpected drawing signature");
        String family;
        if (classic) family = "classic";
        else if (cursor) family = "cursor";
        else if (pose) family = staticText ? "pose-static" : "pose";
        else family = width ? "graphics-int" : "graphics";
        var font = Type.getArgumentTypes(text.desc)[prefix.isEmpty() ? 0 : 1];
        var field = unique("screen font", base.fields.stream()
            .filter(f -> f.desc.equals(font.getDescriptor()) && (f.access & (ACC_STATIC | ACC_PRIVATE)) == 0).toList());
        String binding = String.join(",", family, render.name, context, owner.name, fill.name, text.name,
            font.getInternalName(), field.name);
        var flags = pause.fields.stream().filter(f -> f.desc.equals("Z") && (f.access & ACC_STATIC) == 0).toList();
        if (declares(pause, "<init>", "(Z)V")) binding += "," + unique("pause visibility", flags).name;
        else if (!flags.isEmpty() || !declares(pause, "<init>", "()V"))
            throw new IllegalArgumentException("Unexpected pause screen state");
        int returns = 0;
        for (var node : render.instructions) if (node.getOpcode() == RETURN) returns++;
        if (returns < 1 || returns > 2) throw new IllegalArgumentException("Unexpected title returns " + returns);
        return new Screens(binding, returns);
    }
}
