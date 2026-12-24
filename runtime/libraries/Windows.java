package axial.trial;

import java.io.*;
import java.util.*;

/**
 * Edits a class that opens windows and shows pictures in them. A method gets another name, and a new one under the old name calls it. New methods
 * have no branches, so this needs neither stack frames nor a library that the game could have in another version.
 */
final class Windows {
    private static final int UTF = 1, INTEGER = 3, LONG = 5, DOUBLE = 6, CLASS = 7, STRING = 8, FIELD = 9, METHOD = 10, NAMED = 12, HANDLE = 15, TYPE = 16, MODULE = 19, PACKAGE = 20;
    private static final int ICONST_0 = 3, ICONST_1 = 4, BIPUSH = 16, LDC_W = 19, LDC2_W = 20, ILOAD = 21, LLOAD = 22, ALOAD = 25, DUP = 89, LOR = 129,
        IRETURN = 172, LRETURN = 173, RETURN = 177, GETSTATIC = 178, INVOKEVIRTUAL = 182, INVOKESPECIAL = 183, INVOKESTATIC = 184, NEW = 187;
    private static final int PUBLIC_STATIC = 9;
    private static final int VISIBLE = 0x20004, MENU_BAR = 0x51002, HIDDEN = 8;

    private final byte[] bytes;
    private final DataInputStream in;
    private final ByteArrayOutputStream pool = new ByteArrayOutputStream(), added = new ByteArrayOutputStream();
    private final DataOutputStream constants = new DataOutputStream(pool), methods = new DataOutputStream(added);
    private final Map<Integer, String> texts = new HashMap<>();
    private int count;

    Windows(byte[] bytes) {
        this.bytes = bytes;
        in = new DataInputStream(new ByteArrayInputStream(bytes));
    }

    byte[] glfw() throws IOException { return edit("org/lwjgl/glfw/GLFW"); }

    byte[] sdl() throws IOException { return edit("org/lwjgl/sdl/SDLVideo"); }

    private int at() throws IOException { return bytes.length - in.available(); }

    private byte[] edit(String owner) throws IOException {
        in.skipBytes(8);
        count = in.readUnsignedShort();
        int start = at();
        for (int i = 1; i < count; i++) {
            int tag = in.readUnsignedByte();
            if (tag == UTF) texts.put(i, in.readUTF());
            else if (tag == LONG || tag == DOUBLE) {
                in.skipBytes(8);
                i++;
            } else in.skipBytes(tag == CLASS || tag == STRING || tag == TYPE || tag == MODULE || tag == PACKAGE ? 2 : tag == HANDLE ? 3 : 4);
        }
        int body = at();
        in.skipBytes(6);
        in.skipBytes(2 * in.readUnsignedShort());
        members(null);
        int from = at();
        // Two passes, because one method can only use what the class has.
        List<int[]> found = new ArrayList<>();
        members(found);
        int end = at();
        byte[] edited = bytes.clone();
        Set<String> names = new HashSet<>();
        for (int[] method : found) names.add(texts.get(method[1]));
        int all = found.size();
        for (int[] method : found) {
            String name = texts.get(method[1]), type = texts.get(method[2]);
            byte[] code = code(owner, name, type, names);
            if (code == null) continue;
            int hidden = text("axial$" + name);
            edited[method[0] + 2] = (byte) (hidden >> 8);
            edited[method[0] + 3] = (byte) hidden;
            add(method[1], method[2], type, code);
            all++;
        }
        ByteArrayOutputStream result = new ByteArrayOutputStream(bytes.length + 2048);
        DataOutputStream out = new DataOutputStream(result);
        out.write(bytes, 0, 8);
        out.writeShort(count);
        out.write(bytes, start, body - start);
        pool.writeTo(out);
        out.write(bytes, body, from - body);
        out.writeShort(all);
        out.write(edited, from + 2, end - from - 2);
        added.writeTo(out);
        out.write(bytes, end, bytes.length - end);
        return result.toByteArray();
    }

    /** What stands under the old name, or null if the method stays. */
    private byte[] code(String owner, String name, String type, Set<String> names) throws IOException {
        ByteArrayOutputStream code = new ByteArrayOutputStream();
        DataOutputStream out = new DataOutputStream(code);
        switch (name) {
            case "glfwInit":
                // Without a menu bar the game also stays out of the Dock.
                if (!names.contains("glfwInitHint")) return null;
                hint(out, owner, "glfwInitHint", MENU_BAR);
                break;
            case "glfwCreateWindow": hint(out, owner, "glfwWindowHint", VISIBLE); break;
            case "SDL_CreateWindow": break;
            case "glfwSwapBuffers": case "SDL_GL_SwapWindow": frame(out); break;
            case "glfwShowWindow": case "glfwFocusWindow": case "glfwRequestWindowAttention": case "glfwMaximizeWindow":
                out.writeByte(RETURN);
                return code.toByteArray();
            case "SDL_ShowWindow": case "SDL_RaiseWindow": case "SDL_MaximizeWindow":
                out.writeByte(ICONST_1);
                out.writeByte(IRETURN);
                return code.toByteArray();
            default: return null;
        }
        int slot = 0;
        for (int i = 1; type.charAt(i) != ')'; i++) {
            char kind = type.charAt(i);
            out.writeByte(kind == 'I' ? ILOAD : kind == 'J' ? LLOAD : ALOAD);
            out.writeByte(slot);
            slot += kind == 'J' ? 2 : 1;
            if (kind == 'L') i = type.indexOf(';', i);
        }
        if (name.equals("SDL_CreateWindow")) {
            // Its last argument holds the flags of the window.
            out.writeByte(LDC2_W);
            out.writeShort(count);
            constants.writeByte(LONG);
            constants.writeLong(HIDDEN);
            count += 2;
            out.writeByte(LOR);
        }
        use(out, INVOKESTATIC, METHOD, owner, "axial$" + name, type);
        out.writeByte(type.endsWith("V") ? RETURN : type.endsWith("J") ? LRETURN : IRETURN);
        return code.toByteArray();
    }

    private void hint(DataOutputStream out, String owner, String name, int hint) throws IOException {
        out.writeByte(LDC_W);
        out.writeShort(count++);
        constants.writeByte(INTEGER);
        constants.writeInt(hint);
        out.writeByte(ICONST_0);
        use(out, INVOKESTATIC, METHOD, owner, name, "(II)V");
    }

    /** Each picture that the game shows leaves an empty line. Only classes of Java are there for every loader. */
    private void frame(DataOutputStream out) throws IOException {
        String stream = "java/io/FileOutputStream", file = "java/io/FileDescriptor";
        out.writeByte(NEW);
        out.writeShort(pair(CLASS, text(stream), 0));
        out.writeByte(DUP);
        use(out, GETSTATIC, FIELD, file, "err", "L" + file + ";");
        use(out, INVOKESPECIAL, METHOD, stream, "<init>", "(L" + file + ";)V");
        out.writeByte(BIPUSH);
        out.writeByte('\n');
        use(out, INVOKEVIRTUAL, METHOD, stream, "write", "(I)V");
    }

    private void use(DataOutputStream out, int how, int kind, String owner, String name, String type) throws IOException {
        int holder = pair(CLASS, text(owner), 0), what = pair(NAMED, text(name), text(type));
        out.writeByte(how);
        out.writeShort(pair(kind, holder, what));
    }

    private int text(String text) throws IOException {
        constants.writeByte(UTF);
        constants.writeUTF(text);
        return count++;
    }

    private int pair(int tag, int first, int second) throws IOException {
        constants.writeByte(tag);
        constants.writeShort(first);
        if (tag != CLASS) constants.writeShort(second);
        return count++;
    }

    private void add(int name, int type, String signature, byte[] code) throws IOException {
        methods.writeShort(PUBLIC_STATIC);
        methods.writeShort(name);
        methods.writeShort(type);
        methods.writeShort(1);
        methods.writeShort(text("Code"));
        methods.writeInt(code.length + 12);
        // No argument list here is longer than this.
        methods.writeShort(16);
        methods.writeShort(16);
        methods.writeInt(code.length);
        methods.write(code);
        methods.writeShort(0);
        methods.writeShort(0);
    }

    /** Walks fields or methods, and notes the place, name and type of each. */
    private void members(List<int[]> found) throws IOException {
        for (int left = in.readUnsignedShort(); left > 0; left--) {
            int[] member = {at(), 0, 0};
            in.skipBytes(2);
            member[1] = in.readUnsignedShort();
            member[2] = in.readUnsignedShort();
            for (int more = in.readUnsignedShort(); more > 0; more--) {
                in.skipBytes(2);
                in.skipBytes(in.readInt());
            }
            if (found != null) found.add(member);
        }
    }
}
