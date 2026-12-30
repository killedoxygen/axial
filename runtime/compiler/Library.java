package axial;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * Classes of a loader that its patched archive does not hold. The table serves them with these edits, which take
 * what the run that linked them kept. A class with another shape stays as it is.
 */
final class Library {
    private static final String LOAD = "axial/load/", OBJECT = "Ljava/lang/Object;", LIST = "Ljava/util/List;", PATH = "Ljava/nio/file/Path;";

    private interface Edit { boolean apply(ClassNode type, String helper); }

    private record Part(String type, String helper, Edit edit) {}

    private static final List<Part> PARTS = List.of(
        new Part("net/neoforged/fml/loading/modscan/Scanner", "Scans", Library::scanner),
        new Part("net/neoforged/fml/loading/moddiscovery/Scanner", "Scans", Library::scanner),
        new Part("net/minecraftforge/fml/loading/moddiscovery/Scanner", "Scans", Library::scanner),
        new Part("net/neoforged/fml/loading/BackgroundWaiter", "Waits", Library::waits),
        new Part("net/minecraftforge/fml/loading/BackgroundWaiter", "Waits", Library::waits),
        new Part("cpw/mods/modlauncher/ModuleLayerHandler", "Modules", Library::modules),
        new Part("net/minecraftforge/coremod/CoreModEngine", "Scripts", Library::scripts),
        new Part("net/minecraftforge/accesstransformer/parser/AccessTransformerList", "Accesses", Library::accesses),
        new Part("net/neoforged/accesstransformer/parser/AccessTransformerList", "Accesses", Library::accesses),
        new Part("net/neoforged/fml/earlydisplay/PerformanceInfo", "Usage", Library::usage),
        new Part("net/neoforged/fml/earlydisplay/render/elements/PerformanceElement", "Usage", Library::usage),
        new Part("net/neoforged/fml/loading/targets/CommonLaunchHandler", "Logs", Library::logs),
        new Part("net/minecraftforge/fml/loading/targets/CommonLaunchHandler", "Logs", Library::logs),
        new Part("net/minecraftforge/fml/loading/FMLConfig", null, Library::settings),
        new Part("net/neoforged/fml/loading/FMLConfig", null, Library::settings),
        new Part("net/minecraftforge/fml/ModWorkManager", null, Library::turns),
        new Part("net/minecraftforge/fml/ModWorkManager$LazyInit", null, Library::turns));

    private Library() {}

    /** Every edited class and its helpers, each with another class of its archive. */
    static Map<String, String> edit(Map<String, byte[]> classes, Set<String> plain) throws IOException {
        var edited = new HashMap<String, String>();
        for (var part : PARTS) {
            byte[] original = classes.get(part.type);
            // Forge 1.16.5 creates its mods with a class that its game loads. No helper has a place there.
            boolean own = plain.contains(part.type);
            if (original == null || !own && part.helper != null) continue;
            String folder = part.type.substring(0, part.type.lastIndexOf('/') + 1), prefix = folder + "Axial";
            var type = new ClassNode();
            new ClassReader(original).accept(type, 0);
            if (!part.edit.apply(type, prefix + part.helper)) continue;
            var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
            type.accept(writer);
            var neighbor = Facts.named(new ClassReader(original)).stream().filter(name -> name.startsWith(folder) && !name.startsWith(part.type)
                && name.indexOf('/', folder.length()) < 0).sorted().findFirst();
            // No other package of a loader is open to its helpers.
            var helpers = new ArrayDeque<>(part.helper == null ? List.of() : List.of(LOAD + part.helper));
            while (!helpers.isEmpty()) {
                String helper = helpers.pop(), copy = prefix + helper.substring(LOAD.length());
                if (classes.containsKey(copy)) continue;
                try (var source = Library.class.getResourceAsStream("/" + helper + ".class")) {
                    byte[] bytes = source.readAllBytes();
                    classes.put(copy, renamed(bytes, prefix));
                    helpers.addAll(Loaders.helpers(bytes));
                }
                plain.add(copy);
                neighbor.ifPresent(name -> edited.put(copy, name));
            }
            classes.put(part.type, writer.toByteArray());
            if (own) neighbor.ifPresent(name -> edited.put(part.type, name));
        }
        return edited;
    }

    /** A copy for another package. */
    static byte[] renamed(byte[] helper, String prefix) {
        var writer = new ClassWriter(0);
        new ClassReader(helper).accept(new ClassRemapper(writer, new Remapper(ASM9) {
            @Override public String map(String name) { return name.startsWith(LOAD) ? prefix + name.substring(LOAD.length()) : name; }
        }), 0);
        return writer.toByteArray();
    }

    /** It looks for annotations in every class of every mod. */
    private static boolean scanner(ClassNode type, String helper) {
        String find = "(Ljava/util/function/Consumer;)V", open = "(" + PATH + "[Ljava/nio/file/OpenOption;)Ljava/io/InputStream;";
        int finds = 0, opens = 0;
        for (var method : type.methods) for (var node : method.instructions) {
            if (!(node instanceof MethodInsnNode call)) continue;
            if (call.name.equals("scanFile") && call.desc.equals(find)) {
                finds++;
                call.setOpcode(INVOKESTATIC);
                call.name = "scan";
                call.desc = find.replace("(", "(" + OBJECT);
            } else if (call.owner.equals("java/nio/file/Files") && call.name.equals("newInputStream") && call.desc.equals(open)) {
                opens++;
                call.name = "open";
            } else continue;
            call.owner = helper;
            call.itf = false;
        }
        return finds == 1 && opens == 1;
    }

    /** It looks only now and then whether the game is ready to start. */
    private static boolean waits(ClassNode type, String helper) {
        for (var method : type.methods) {
            VarInsnNode work = null;
            for (var node : method.instructions) if (node instanceof MethodInsnNode call) {
                if (call.name.equals("submit") && call.desc.endsWith(")Ljava/util/concurrent/Future;") && call.getNext() instanceof VarInsnNode kept) work = kept;
                if (work == null || !call.owner.equals("java/lang/Thread") || !call.name.equals("sleep") || !call.desc.equals("(J)V")) continue;
                method.instructions.insertBefore(call, new VarInsnNode(ALOAD, work.var));
                method.instructions.set(call, new MethodInsnNode(INVOKESTATIC, helper, "sleep", "(JLjava/util/concurrent/Future;)V", false));
                return true;
            }
        }
        return false;
    }

    /** Its window shows how busy the processor is. */
    private static boolean usage(ClassNode type, String helper) {
        String system = "com/sun/management/OperatingSystemMXBean";
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.owner.equals(system) && call.name.equals("getProcessCpuLoad")) {
                method.instructions.set(call, new MethodInsnNode(INVOKESTATIC, helper, "of", "(L" + system + ";)D", false));
                return true;
            }
        return false;
    }

    /** It sets the log up again with a file of its own. The class that does so loads long before. */
    private static boolean logs(ClassNode type, String helper) {
        String core = "org/apache/logging/log4j/core/", source = "L" + core + "config/ConfigurationSource;";
        var steps = new HashMap<String, MethodInsnNode>();
        String file = null;
        MethodNode made = null;
        for (var method : type.methods) {
            if (method.name.equals("<clinit>")) made = method;
            for (var node : method.instructions) {
                if (node instanceof LdcInsnNode text && text.cst instanceof String name && name.endsWith(".xml")) file = name;
                if (node instanceof MethodInsnNode call && call.owner.startsWith(core) && steps.put(call.name, call) != null) return false;
            }
        }
        var read = steps.get("getConfiguration");
        if (made == null || file == null || !steps.keySet().equals(Set.of("getInstance", "getContext", "fromUri", "getConfiguration", "reconfigure"))
            || !read.desc.equals("(L" + core + "LoggerContext;" + source + ")L" + core + "config/Configuration;")) return false;
        var start = new InsnList();
        start.add(new LdcInsnNode(Type.getObjectType(type.name)));
        start.add(new LdcInsnNode(file));
        for (String step : List.of("getInstance", "getContext", "fromUri", "getConfiguration")) start.add(new LdcInsnNode(axial.Edit.handle(steps.get(step))));
        start.add(new MethodInsnNode(INVOKESTATIC, helper, "ahead", "(Ljava/lang/Class;Ljava/lang/String;" + axial.Edit.HANDLE.repeat(4) + ")V", false));
        made.instructions.insert(start);
        var asks = new InsnList();
        asks.add(new LdcInsnNode(new Handle(H_INVOKEVIRTUAL, core + "config/ConfigurationSource", "getInputStream", "()Ljava/io/InputStream;", false)));
        asks.add(new LdcInsnNode(axial.Edit.handle(read)));
        asks.add(new MethodInsnNode(INVOKESTATIC, helper, "read", "(" + OBJECT.repeat(3) + axial.Edit.HANDLE.repeat(2) + ")" + OBJECT, false));
        asks.add(new TypeInsnNode(CHECKCAST, core + "config/Configuration"));
        for (var method : type.methods) if (method.instructions.contains(read)) {
            method.instructions.insert(read, asks);
            method.instructions.remove(read);
        }
        return true;
    }

    /** It asks Java once which module reads which. */
    static boolean modules(ClassNode type, String helper) {
        int asks = 0;
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.owner.equals("java/lang/module/Configuration") && call.name.equals("resolveAndBind") && call.getOpcode() == INVOKESTATIC) {
                call.owner = helper;
                asks++;
            }
        return asks == 1;
    }

    private static boolean scripts(ClassNode type, String helper) {
        int loads = 0, asks = 0;
        for (var method : type.methods) {
            if (method.name.equals("loadCoreMod") && method.desc.endsWith(")V") && Type.getArgumentCount(method.desc) == 1) {
                loads++;
                unless(method, new VarInsnNode(ALOAD, 1), new MethodInsnNode(INVOKESTATIC, helper, "later", "(" + OBJECT + ")Z", false));
            } else if (method.name.equals("initializeCoreMods") && method.desc.equals("()" + LIST)) {
                asks++;
                var own = new LabelNode();
                var known = new InsnList();
                for (var node : List.of(new VarInsnNode(ALOAD, 0), new MethodInsnNode(INVOKESTATIC, helper, "known", "(" + OBJECT + ")" + LIST, false),
                    new InsnNode(DUP), new JumpInsnNode(IFNULL, own), new InsnNode(ARETURN), own, new FrameNode(F_SAME1, 0, null, 1, new Object[]{"java/util/List"}),
                    new InsnNode(POP), new InsnNode(NOP))) known.add(node);
                method.instructions.insert(known);
            }
        }
        return loads == 1 && asks == 1;
    }

    /** Files wait for the first question. Every other public method asks one, or changes what the next file means. */
    private static boolean accesses(ClassNode type, String helper) {
        int loads = 0;
        for (var method : type.methods) {
            if ((method.access & (ACC_PUBLIC | ACC_STATIC)) != ACC_PUBLIC || method.name.startsWith("<")) continue;
            if (!method.name.equals("loadFromPath")) {
                method.instructions.insert(new MethodInsnNode(INVOKESTATIC, helper, "now", "(" + OBJECT + ")V", false));
                method.instructions.insert(new VarInsnNode(ALOAD, 0));
                continue;
            }
            int count = Type.getArgumentCount(method.desc);
            if (!method.desc.startsWith("(" + PATH) || !method.desc.endsWith(")V") || count > 2) return false;
            loads++;
            var file = new ArrayList<AbstractInsnNode>(List.of(new VarInsnNode(ALOAD, 0), new InsnNode(ICONST_0 + count), new TypeInsnNode(ANEWARRAY, "java/lang/Object")));
            for (int i = 0; i < count; i++) file.addAll(List.of(new InsnNode(DUP), new InsnNode(ICONST_0 + i), new VarInsnNode(ALOAD, i + 1), new InsnNode(AASTORE)));
            file.add(new MethodInsnNode(INVOKESTATIC, helper, "later", "(" + OBJECT + "[" + OBJECT + ")Z", false));
            unless(method, file.toArray(AbstractInsnNode[]::new));
        }
        return loads == 1;
    }

    /**
     * The settings of the loader. It loads them twice and stores them each time before it reads their file. The window
     * that it opens in between asks for them on another thread and ends the game when they are still empty. A second
     * object reads the file here, and the one that everybody asks takes the settings over once they are complete.
     */
    private static boolean settings(ClassNode type, String helper) {
        String load = "loadFrom", loads = "(" + PATH + ")V";
        var fields = type.fields.stream().filter(field -> (field.access & ACC_STATIC) == 0).toList();
        var original = type.methods.stream().filter(method -> method.name.equals(load) && method.desc.equals(loads) && (method.access & ACC_STATIC) == 0).findFirst();
        var made = type.methods.stream().filter(method -> method.name.equals("<init>")).toList();
        if (fields.size() != 1 || original.isEmpty() || made.size() != 1 || !made.get(0).desc.equals("()V")
            || Arrays.stream(made.get(0).instructions.toArray()).filter(node -> node.getOpcode() >= 0).count() != 3) return false;
        var own = original.get();
        var field = fields.get(0);
        var method = new MethodNode(own.access, load, loads, null, own.exceptions.toArray(String[]::new));
        own.name = "axial$" + load;
        own.access = ACC_PRIVATE | ACC_SYNTHETIC;
        method.visitTypeInsn(NEW, type.name);
        method.visitInsn(DUP);
        method.visitMethodInsn(INVOKESPECIAL, type.name, "<init>", "()V", false);
        method.visitVarInsn(ASTORE, 2);
        method.visitVarInsn(ALOAD, 2);
        method.visitVarInsn(ALOAD, 1);
        method.visitMethodInsn(INVOKESPECIAL, type.name, own.name, loads, false);
        method.visitVarInsn(ALOAD, 0);
        method.visitVarInsn(ALOAD, 2);
        method.visitFieldInsn(GETFIELD, type.name, field.name, field.desc);
        method.visitFieldInsn(PUTFIELD, type.name, field.name, field.desc);
        method.visitInsn(RETURN);
        type.methods.add(method);
        return true;
    }

    /**
     * Forge creates all mods at once, also one that asks to come after another. Two of them can then write to the same
     * plain table, and a prepared start brings them closer together. They take turns here, as with one thread in the
     * settings of the loader. NeoForge lets a mod wait for those that it depends on.
     */
    private static boolean turns(ClassNode type, String helper) {
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof TypeInsnNode made && made.getOpcode() == NEW && made.desc.equals("java/util/concurrent/ForkJoinPool")
                && made.getNext().getOpcode() == DUP && made.getNext().getNext() instanceof VarInsnNode threads && threads.getOpcode() == ILOAD) {
                method.instructions.set(threads, new InsnNode(ICONST_1));
                return true;
            }
        return false;
    }

    /** Leave a method when a helper says so. */
    private static void unless(MethodNode method, AbstractInsnNode... asks) {
        var own = new LabelNode();
        var start = new InsnList();
        for (var node : asks) start.add(node);
        for (var node : List.of(new JumpInsnNode(IFEQ, own), new InsnNode(RETURN), own, new FrameNode(F_SAME, 0, null, 0, null), new InsnNode(NOP))) start.add(node);
        method.instructions.insert(start);
    }
}
