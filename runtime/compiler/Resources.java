package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** Resolve one definition boundary per resource operation. */
final class Resources {
    static final String PACK = "net/minecraft/server/packs/";
    static final String FONT = "net/minecraft/client/gui/font/";
    static final String GLYPH = "com/mojang/blaze3d/font/";
    static final String UNIHEX = FONT + "providers/UnihexProvider";
    static final String PLATFORM = "com/mojang/blaze3d/platform/";
    static final String HANDLE = "Ljava/lang/invoke/MethodHandle;";

    static void expect(boolean ok, String role) {
        if (!ok) throw new Refused(Reason.BEHAVIOR, role);
    }

    static MethodNode method(ClassNode type, Member member) {
        return type.methods.stream().filter(m -> m.name.equals(member.name()) && m.desc.equals(member.descriptor()))
            .findFirst().orElseThrow();
    }

    static MethodInsnNode helper(String owner, String name, String desc) {
        return new MethodInsnNode(INVOKESTATIC, "axial/runtime/" + owner, name, desc, false);
    }

    static String stages(Contracts c) {
        String pipeline = "com/mojang/blaze3d/pipeline/";
        String compiler = pipeline + "GlslCompiler", memory = "org/lwjgl/system/MemoryUtil";
        String renderer = "net/minecraft/client/renderer/";
        String buffer = "Ljava/nio/ByteBuffer;", object = "Ljava/lang/Object;", string = "Ljava/lang/String;";
        var builder = c.replace(pipeline + "PipelineBuilder");
        c.type(renderer + "ShaderManager$Configs");
        var allocate = c.method(memory, "memCalloc", ACC_PUBLIC | ACC_STATIC, "(I)" + buffer);
        var compile = c.method(compiler, "compileToSpv", ACC_PUBLIC, "(" + string.repeat(2)
            + "Lcom/mojang/renderpearl/api/pipeline/ShaderType;L" + renderer + "ShaderDefines;L"
            + pipeline + "ShaderSource;Lcom/mojang/renderpearl/api/device/DeviceInfo;)" + buffer);
        int stages = 0;
        for (var method : builder.methods) {
            var code = method.instructions;
            for (var node : code.toArray()) {
                if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKEVIRTUAL
                        || !call.owner.equals(compiler) || !call.name.equals(compile.name())
                        || !call.desc.equals(compile.descriptor())) continue;
                code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKEVIRTUAL, compiler, call.name, call.desc, false)));
                code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKESTATIC, memory, allocate.name(), allocate.descriptor(), false)));
                code.set(call, helper("Shaders", "compile", "(" + object + string.repeat(2) + object.repeat(4)
                    + HANDLE.repeat(2) + ")" + buffer));
                stages++;
            }
        }
        expect(stages == 1, compiler);
        return "pristine_spirv";
    }

    static String reader(Contracts c) {
        String owner = PACK + "resources/Resource";
        var type = c.replace(owner);
        var open = c.method(owner, "openAsReader", ACC_PUBLIC, "()Ljava/io/BufferedReader;");
        var reader = method(type, open);
        c.calls(owner, open, owner, c.method(owner, "open", ACC_PUBLIC, "()Ljava/io/InputStream;"));
        int matches = 0;
        for (var node : reader.instructions)
            if (node instanceof MethodInsnNode call && call.owner.equals("java/io/BufferedReader")
                    && call.name.equals("<init>") && call.desc.equals("(Ljava/io/Reader;)V")) {
                reader.instructions.insertBefore(call, new IntInsnNode(SIPUSH, 512));
                call.desc = "(Ljava/io/Reader;I)V";
                matches++;
            }
        expect(matches == 1, owner);
        var supplier = c.field(owner, "streamSupplier", ACC_PRIVATE | ACC_FINAL, "L" + PACK + "resources/IoSupplier;");
        var end = reader.instructions.getLast();
        expect(end.getOpcode() == ARETURN, owner);
        reader.instructions.insertBefore(end, new InsnNode(DUP));
        reader.instructions.insertBefore(end, new VarInsnNode(ALOAD, 0));
        reader.instructions.insertBefore(end, new FieldInsnNode(GETFIELD, type.name, supplier.name(), supplier.descriptor()));
        reader.instructions.insertBefore(end, new VarInsnNode(ALOAD, 0));
        reader.instructions.insertBefore(end, new LdcInsnNode(Type.getObjectType(type.name)));
        reader.instructions.insertBefore(end, helper("PackIndex", "opened",
            "(Ljava/io/BufferedReader;Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Class;)V"));
        return "utf8";
    }

    static String archives(Contracts c) {
        String owner = PACK + "FilePackResources";
        var type = c.replace(owner);
        int matches = 0;
        for (var method : type.methods) {
            for (var node : method.instructions.toArray()) {
                if (node instanceof MethodInsnNode call && call.owner.equals("java/util/zip/ZipFile")
                        && call.name.equals("entries") && call.desc.equals("()Ljava/util/Enumeration;")) {
                    method.instructions.set(call, helper("Resources", "entries", "(Ljava/util/zip/ZipFile;)Ljava/util/Enumeration;"));
                    matches++;
                }
            }
        }
        expect(matches == 2, owner);
        return "zip";
    }

    static String textures(Contracts c) {
        String owner = PLATFORM + "TextureUtil";
        var type = c.replace(owner);
        var read = method(type, c.method(owner, "readResource", ACC_STATIC | ACC_PUBLIC,
            "(Ljava/io/InputStream;)Ljava/nio/ByteBuffer;"));
        var channel = c.method(owner, "readResource", ACC_STATIC | ACC_PRIVATE,
            "(Ljava/nio/channels/ReadableByteChannel;I)Ljava/nio/ByteBuffer;");
        expect(calls(read).stream().filter(call -> call.owner().equals(type.name)
            && call.key().equals(channel.name() + channel.descriptor())).count() == 2, owner);
        String image = PLATFORM + "NativeImage";
        var bindings = Map.of("Image", c.names.type(image));
        Template.bind(type, read, "Pixels", bindings);
        if (type.methods.stream().noneMatch(m -> m.name.equals("solidify"))) return "zip_stream";
        var solidify = c.method(owner, "solidify", ACC_PUBLIC | ACC_STATIC, "(L" + image + ";)V");
        c.method(image, "getPixels", ACC_PUBLIC, "()[I");
        c.calls(owner, solidify, image, c.method(image, "setPixel", ACC_PUBLIC, "(III)V"));
        c.calls(owner, solidify, image, c.method(image, "getWidth", ACC_PUBLIC, "()I"));
        Template.bind(type, method(type, solidify), "Pixels", bindings);
        return "zip_stream_and_solidify";
    }

    static String cutout(Contracts c) {
        String owner = "net/minecraft/client/renderer/texture/MipmapGenerator", image = PLATFORM + "NativeImage";
        var type = c.replace(owner);
        var coverage = c.method(owner, "alphaTestCoverage", ACC_PRIVATE | ACC_STATIC, "(L" + image + ";FF)F");
        for (String size : List.of("getWidth", "getHeight"))
            c.calls(owner, coverage, image, c.method(image, size, ACC_PUBLIC, "()I"));
        c.calls(owner, coverage, image, c.method(image, "getPixel", ACC_PUBLIC, "(II)I"));
        Template.bind(type, method(type, coverage), "Pixels", Map.of("Image", c.names.type(image)));
        return "bilinear_4x4";
    }

    static String fonts(Contracts c) {
        String owner = FONT + "FontManager";
        var type = c.replace(owner);
        String glyph = GLYPH + "GlyphProvider", conditional = glyph + "$Conditional";
        boolean wrapped = c.inputs.definition(c.names.type(conditional)) != null;
        String desc = "(Ljava/util/List;L" + (wrapped ? conditional : glyph) + ";)V";
        var load = method(type, c.method(owner, "finalizeProviderLoading", ACC_PRIVATE, desc));
        var code = new InsnList();
        code.add(new VarInsnNode(ALOAD, 1));
        if (wrapped) {
            var provider = c.method(conditional, "provider", ACC_PUBLIC, "()L" + glyph + ";");
            code.add(new LdcInsnNode(new Handle(H_INVOKEVIRTUAL, c.names.type(conditional), provider.name(), provider.descriptor(), false)));
        } else code.add(new InsnNode(ACONST_NULL));
        for (var eager : List.of(FONT + "AllMissingGlyphProvider", FONT + "providers/BitmapProvider", GLYPH + "SpaceProvider", UNIHEX))
            code.add(new LdcInsnNode(Type.getObjectType(c.type(eager).name)));
        code.add(helper("Resources", "eager", "(Ljava/util/List;" + HANDLE + "Ljava/lang/Class;".repeat(4) + ")Z"));
        var lazy = new LabelNode();
        code.add(new JumpInsnNode(IFEQ, lazy));
        code.add(new InsnNode(RETURN));
        code.add(lazy);
        code.add(new FrameNode(F_SAME, 0, null, 0, null));
        var add = load.instructions.getFirst();
        for (int op : new int[]{ALOAD, ICONST_0, ALOAD}) {
            expect(add != null && add.getOpcode() == op, owner);
            add = add.getNext();
        }
        expect(add instanceof MethodInsnNode call && call.owner.equals("java/util/List") && call.name.equals("add")
            && call.desc.equals("(ILjava/lang/Object;)V") && add.getNext() instanceof TypeInsnNode set
            && set.desc.equals("it/unimi/dsi/fastutil/ints/IntOpenHashSet") && load.instructions.getLast().getOpcode() == RETURN, owner);
        load.instructions.insert(add, code);
        return wrapped ? "conditional" : "direct";
    }

    static String glyphs(Contracts c) {
        var type = c.replace(UNIHEX);
        Recipes.glyphs(c, type);
        var decode = method(type, c.method(UNIHEX, "decodeHex", ACC_PRIVATE | ACC_STATIC, "(IB)I"));
        var code = decode.instructions;
        var start = code.getFirst();
        expect(start instanceof VarInsnNode input && input.var == 1 && start.getNext() instanceof TableSwitchInsnNode table
            && table.min == '0' && table.max == 'F', UNIHEX);
        // Leave the original exception and line-number formatting intact.
        var fast = new InsnList();
        fast.add(new VarInsnNode(ILOAD, 1));
        fast.add(helper("Resources", "digit", "(B)I"));
        fast.add(new InsnNode(DUP));
        var bad = new LabelNode();
        fast.add(new JumpInsnNode(IFLT, bad));
        fast.add(new InsnNode(IRETURN));
        fast.add(bad);
        fast.add(new FrameNode(F_SAME1, 0, null, 1, new Object[]{INTEGER}));
        fast.add(new InsnNode(POP));
        code.insert(fast);
        return "uppercase";
    }
}
