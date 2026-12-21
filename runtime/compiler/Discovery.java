package axial;

import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.function.Predicate;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static axial.Resources.*;
import static org.objectweb.asm.Opcodes.*;

/** Only client definitions participate in inference. Library and loader names are never candidates. */
final class Discovery {
    private static final String ZIP = "java/util/zip/ZipFile";
    private static final String VOICE = "com/mojang/text2speech/Narrator";
    private final List<ClassNode> candidates = new ArrayList<>();

    static boolean unmapped(Set<String> types) {
        boolean main = types.contains("net/minecraft/client/main/Main");
        boolean applet = types.contains("net/minecraft/client/MinecraftApplet");
        return main != applet && applet == types.contains("net/minecraft/client/Minecraft");
    }

    Discovery(Inputs inputs) {
        for (String name : inputs.types()) {
            var definition = inputs.definition(name);
            // Filter before allocating instruction trees. Constants only identify candidates.
            String pool = new String(definition.bytes(), StandardCharsets.ISO_8859_1);
            if (pool.contains(ZIP) || pool.contains(VOICE) || pool.contains("javax/imageio/ImageIO")
                    || pool.contains("Ljava/util/concurrent/Executor;Ljava/util/concurrent/Executor;")
                    || pool.contains("textures/gui/title/mojang.png") || pool.contains("Ljava/util/function/Predicate;")
                    || pool.contains("com/google/common/collect/ImmutableList")
                    && pool.contains("com/google/common/collect/ImmutableMap"))
                candidates.add(definition.parse());
        }
    }

    List<Families.Family> families() {
        return List.of(
            new Families.Family("archive_index", List.of(), this::archive),
            new Families.Family("speech", List.of(), this::speech),
            new Families.Family("texture_io", List.of(), this::images),
            new Families.Family("mipmap_gamma", List.of(), this::mipmaps),
            new Families.Family("state_construction", List.of(), this::states, StateLink::emit),
            new Families.Family("preparation_cache", List.of(), this::reload),
            new Families.Family("splash_exit", List.of("preparation_cache"), this::splash),
            new Families.Family("multipart_predicates", List.of("preparation_cache", "state_construction"), this::multipart)
        );
    }

    static <T> T unique(Collection<T> values, Predicate<T> matches, String role) {
        T result = null;
        for (T value : values) {
            if (!matches.test(value)) continue;
            if (result != null) throw new Refused(Reason.AMBIGUOUS_MEMBER, role);
            result = value;
        }
        if (result == null) throw new Refused(Reason.MISSING_MEMBER, role);
        return result;
    }

    static boolean calls(ClassNode type, String owner, String name) {
        for (var method : type.methods)
            for (var node : method.instructions)
                if (node instanceof MethodInsnNode call && call.owner.equals(owner) && call.name.equals(name))
                    return true;
        return false;
    }

    private String archive(Contracts c) {
        var pack = unique(candidates, t -> t.fields.stream().anyMatch(f -> f.desc.equals("L" + ZIP + ";"))
            && calls(t, ZIP, "getEntry") && calls(t, ZIP, "getInputStream")
            && (calls(t, ZIP, "close") || calls(t, "org/apache/commons/io/IOUtils", "closeQuietly")), "pack");
        var type = c.replace(pack.name);
        String archive = "axial/runtime/PackArchive";
        int allocations = 0, constructors = 0;
        for (var method : type.methods) {
            for (var node : method.instructions) {
                if (node instanceof TypeInsnNode create && create.getOpcode() == NEW && create.desc.equals(ZIP)) {
                    create.desc = archive;
                    allocations++;
                }
                if (node instanceof MethodInsnNode call && call.owner.equals(ZIP) && call.name.equals("<init>")) {
                    expect(call.desc.equals("(Ljava/io/File;)V"), type.name);
                    call.owner = archive;
                    constructors++;
                }
            }
        }
        expect(allocations > 0 && allocations == constructors, type.name);
        return "pack_archive";
    }

    private String speech(Contracts c) {
        var voice = unique(candidates, t -> calls(t, VOICE, "getNarrator") && calls(t, VOICE, "active")
            && calls(t, VOICE, "say") && calls(t, VOICE, "clear"), "narrator");
        var type = c.replace(voice.name);
        var api = c.type(VOICE);
        expect((api.access & ACC_INTERFACE) != 0, VOICE);
        int required = ACC_PUBLIC | ACC_ABSTRACT;
        c.method(VOICE, "active", required, "()Z");
        c.method(VOICE, "clear", required, "()V");
        var say = c.method(VOICE, "say", required, "(Ljava/lang/String;)V", "(Ljava/lang/String;Z)V");
        boolean single = say.descriptor().equals("(Ljava/lang/String;)V");
        if (!single) c.method(VOICE, "destroy", required, "()V");
        expect(api.methods.stream().filter(m -> (m.access & ACC_ABSTRACT) != 0).count() == (single ? 3 : 4), VOICE);
        var factory = c.method(VOICE, "getNarrator", ACC_PUBLIC | ACC_STATIC, "()L" + VOICE + ";");
        var init = method(type, c.method(type.name, "<init>", ACC_PUBLIC, "()V"));
        var code = init.instructions;
        var call = unique(Arrays.asList(code.toArray()), n -> n instanceof MethodInsnNode m &&
            m.owner.equals(VOICE) && m.name.equals(factory.name()) && m.desc.equals(factory.descriptor()), VOICE);
        String helper = "axial/runtime/Speech";
        code.insertBefore(call, new TypeInsnNode(NEW, helper));
        code.insertBefore(call, new InsnNode(DUP));
        code.set(call, new MethodInsnNode(INVOKESPECIAL, helper, "<init>", "()V", false));
        return "lazy_device";
    }

    private static boolean literal(ClassNode type, String value) {
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof LdcInsnNode constant && constant.cst instanceof String text
                    && text.startsWith(value)) return true;
        return false;
    }

    private String images(Contracts c) {
        String io = "javax/imageio/ImageIO";
        expect(candidates.stream().noneMatch(t -> calls(t, io, "setUseCache")), io);
        var texture = unique(candidates, t -> calls(t, io, "read")
            && calls(t, "org/lwjgl/opengl/GL11", "glTexImage2D"), "texture upload");
        var type = c.replace(texture.name);
        int reads = 0;
        for (var method : type.methods) for (var node : method.instructions) {
            if (node instanceof MethodInsnNode m && m.owner.equals(io) && m.name.equals("read")
                    && m.desc.equals("(Ljava/io/InputStream;)Ljava/awt/image/BufferedImage;")) {
                m.owner = "axial/runtime/Images";
                reads++;
            }
        }
        expect(reads != 0, type.name);
        return "memory_stream";
    }

    private String mipmaps(Contracts c) {
        var texture = unique(candidates, t -> calls(t, "org/lwjgl/opengl/GL11", "glTexImage2D")
            && calls(t, "java/lang/Math", "pow") && calls(t, "javax/imageio/ImageIO", "read"), "mipmap");
        var owner = c.replace(texture.name);
        for (String desc : List.of("(IIIIZ)I", "(IIIII)I")) {
            var blend = unique(owner.methods, m -> m.desc.equals(desc)
                && (m.access & (ACC_PRIVATE | ACC_STATIC)) == (ACC_PRIVATE | ACC_STATIC), desc);
            int channels = 0;
            for (var n : blend.instructions) {
                if (n instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC
                        && call.owner.equals("java/lang/Math") && call.name.equals("pow") && call.desc.equals("(DD)D")
                        && n.getPrevious() instanceof LdcInsnNode power && power.cst.equals(2.2d)) {
                    call.owner = "axial/runtime/Gamma";
                    channels++;
                }
            }
            expect(channels == 4, desc);
        }
        return "linear_channels";
    }

    private static final String RELOAD = "net/minecraft/server/packs/resources/";
    private static final String INSTANCE = RELOAD + "ReloadInstance";

    private String reload(Contracts c) {
        String manager = RELOAD + "ReloadableResourceManager", client = "net/minecraft/client/Minecraft";
        String future = "Ljava/util/concurrent/CompletableFuture;";
        String args = "(" + "Ljava/util/concurrent/Executor;".repeat(2) + future + ")";
        var api = unique(candidates, t -> (t.access & ACC_INTERFACE) != 0
            && t.methods.stream().anyMatch(m -> m.desc.startsWith(args + "L")), manager);
        var factory = unique(api.methods, m -> m.desc.startsWith(args + "L"), manager);
        var impl = unique(candidates, t -> t.interfaces.contains(api.name)
            && t.methods.stream().anyMatch(m -> m.desc.equals(factory.desc)), manager);
        var game = unique(candidates, t -> literal(t, "Stopping!") && calls(t, api.name, factory.name), client);
        var init = unique(game.methods, m -> invokes(m, api.name, factory.name, factory.desc), client);
        var run = unique(game.methods, m -> invokes(m, game.name, init.name, init.desc), client);
        var result = c.physical(org.objectweb.asm.Type.getReturnType(factory.desc).getInternalName());
        var done = unique(result.methods, m -> m.desc.equals("()" + future), INSTANCE);
        c.names.bind(manager, api.name);
        c.names.bind(RELOAD + "SimpleReloadableResourceManager", impl.name);
        c.names.bind(INSTANCE, result.name);
        c.names.bind(client, game.name);
        c.names.bind(client, "init", "()V", init.name);
        c.names.bind(client, "run", "()V", run.name);
        c.names.bind(manager, "createQueuedReload", args + "L" + INSTANCE + ";", factory.name);
        c.names.bind(INSTANCE, "done", done.desc, done.name);
        return Recipes.reload(c);
    }

    private static boolean invokes(MethodNode method, String owner, String name, String desc) {
        for (var node : method.instructions)
            if (node instanceof MethodInsnNode m && m.owner.equals(owner)
                    && m.name.equals(name) && m.desc.equals(desc)) return true;
        return false;
    }

    private String splash(Contracts c) {
        String overlay = "net/minecraft/client/gui/screens/LoadingOverlay";
        var type = unique(candidates, t -> literal(t, "textures/gui/title/mojang.png")
            && calls(t, "java/lang/Runnable", "run"), overlay);
        var fade = unique(type.fields, f -> f.desc.equals("Z"), overlay);
        var finish = unique(type.fields, f -> f.desc.equals("Ljava/lang/Runnable;"), overlay);
        String reload = c.names.type(INSTANCE);
        var check = unique(c.type(INSTANCE).methods, m -> m.desc.equals("()V"), INSTANCE);
        var draw = unique(type.methods, m -> invokes(m, reload, check.name, check.desc), overlay);
        var ready = (MethodInsnNode) unique(Arrays.asList(draw.instructions.toArray()),
            n -> n instanceof MethodInsnNode m && m.owner.equals(reload) && m.desc.equals("()Z")
                && m.getNext() instanceof JumpInsnNode branch && branch.getOpcode() == IFEQ, overlay);
        c.names.bind(overlay, type.name);
        c.names.bind(overlay, "fadeIn", fade.desc, fade.name);
        c.names.bind(overlay, "onFinish", finish.desc, finish.name);
        c.names.bind(INSTANCE, "isDone", "()Z", ready.name);
        c.names.bind(INSTANCE, "checkExceptions", "()V", check.name);
        return Presentation.splash(c);
    }

    private String multipart(Contracts c) {
        String base = "net/minecraft/client/renderer/block/model/multipart/";
        String desc = "(Lnet/minecraft/world/level/block/state/StateDefinition;)Ljava/util/function/Predicate;";
        var key = unique(candidates, t -> literal(t, "Unknown property '")
            && t.methods.stream().anyMatch(m -> m.desc.equals(c.names.descriptor(desc))), base);
        String condition = unique(key.interfaces, s -> true, base);
        var test = unique(c.physical(condition).methods, m -> m.desc.equals(c.names.descriptor(desc))
            && (m.access & ACC_ABSTRACT) != 0, base);
        var selector = unique(candidates, t -> t.methods.stream().anyMatch(m -> m.desc.equals(test.desc)
            && invokes(m, condition, test.name, test.desc)), base);
        var getter = unique(selector.methods, m -> m.desc.equals(test.desc), base);
        c.names.bind(base + "KeyValueCondition", key.name);
        c.names.bind(base + "Condition", condition);
        c.names.bind(base + "Selector", selector.name);
        c.names.bind(base + "Condition", "getPredicate", desc, test.name);
        c.names.bind(base + "Selector", "getPredicate", desc, getter.name);
        return Models.multipart(c);
    }

    private String states(Contracts c) {
        var owner = unique(candidates, t -> calls(t, "com/google/common/collect/ImmutableMap", "copyOf")
            && calls(t, "com/google/common/collect/ImmutableList", "copyOf")
            && calls(t, "com/google/common/collect/Maps", "newLinkedHashMap")
            && t.fields.stream().filter(f -> (f.access & ACC_STATIC) == 0).count() == 3
            && t.methods.stream().anyMatch(m -> m.name.equals("<init>") &&
                (m.desc.endsWith("Ljava/util/Map;)V") || m.desc.contains(";[L"))), "state definition");
        return StateLink.discover(c, owner);
    }
}
