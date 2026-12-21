package axial;

import java.util.*;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static axial.Facts.unique;
import static org.objectweb.asm.Opcodes.*;

/**
 * Find the members behind Minecraft's names when a client carries none. The ordinary contracts
 * still check every binding. Only game code participates, never a library or loader name.
 */
final class Roles {
    private static final String CLIENT = "net/minecraft/client/", GAME = CLIENT + "Minecraft";
    private static final String RELOAD = "net/minecraft/server/packs/resources/", INSTANCE = RELOAD + "ReloadInstance";
    private static final String FUTURE = "Ljava/util/concurrent/CompletableFuture;";
    private static final String CREATE = "(" + "Ljava/util/concurrent/Executor;".repeat(2) + FUTURE;

    static void reload(Program p, Names names) {
        var facts = p.facts();
        String manager = RELOAD + "ReloadableResourceManager";
        var factory = unique(facts.declared(CREATE + ")L"), m -> p.type(m.owner()).isInterface(), manager);
        String impl = unique(facts.implementors(factory.owner()), n -> declares(p, n, factory.descriptor()), manager);
        var stopping = facts.literal("Stopping!");
        var init = unique(facts.calls(factory.owner(), factory.name(), factory.descriptor()),
            call -> stopping.contains(call.owner()), GAME);
        var run = unique(facts.calls(init.owner(), init.method().name, init.method().desc),
            call -> call.owner().equals(init.owner()), GAME);
        String instance = Type.getReturnType(factory.descriptor()).getInternalName();
        var done = unique(p.code(instance).methods, m -> m.desc.equals("()" + FUTURE), INSTANCE);
        names.bind(manager, factory.owner());
        names.bind(RELOAD + "SimpleReloadableResourceManager", impl);
        names.bind(INSTANCE, instance);
        names.bind(GAME, init.owner());
        names.bind(GAME, "init", "()V", init.method().name);
        names.bind(GAME, "run", "()V", run.method().name);
        names.bind(manager, "createQueuedReload", CREATE + ")L" + INSTANCE + ";", factory.name());
        names.bind(INSTANCE, "done", done.desc, done.name);
    }

    static void splash(Program p, Names names) {
        reload(p, names);
        var facts = p.facts();
        String overlay = CLIENT + "gui/screens/LoadingOverlay", reload = names.type(INSTANCE);
        var callbacks = facts.users("java/lang/Runnable", "run");
        var type = p.code(unique(facts.literal("textures/gui/title/mojang.png"), callbacks::contains, overlay));
        var fade = unique(type.fields, f -> f.desc.equals("Z"), overlay);
        var finish = unique(type.fields, f -> f.desc.equals("Ljava/lang/Runnable;"), overlay);
        var check = unique(p.code(reload).methods, m -> m.desc.equals("()V"), INSTANCE);
        var draw = unique(facts.calls(reload, check.name, check.desc), call -> call.owner().equals(type.name), overlay);
        // The only query that a branch consumes before the exception check reports completion.
        var ready = (MethodInsnNode) unique(draw.method().instructions, n -> n instanceof MethodInsnNode m
            && m.owner.equals(reload) && m.desc.equals("()Z")
            && p.flow(draw).use(m) instanceof JumpInsnNode branch && branch.getOpcode() == IFEQ, overlay);
        names.bind(overlay, type.name);
        names.bind(overlay, "fadeIn", fade.desc, fade.name);
        names.bind(overlay, "onFinish", finish.desc, finish.name);
        names.bind(INSTANCE, "isDone", "()Z", ready.name);
        names.bind(INSTANCE, "checkExceptions", "()V", check.name);
    }

    static void multipart(Program p, Names names) {
        String base = CLIENT + "renderer/block/model/multipart/";
        String desc = "(Lnet/minecraft/world/level/block/state/StateDefinition;)Ljava/util/function/Predicate;";
        String actual = names.descriptor(desc);
        var key = unique(p.facts().literal("Unknown property '"), n -> declares(p, n, actual), base);
        String condition = unique(p.code(key).interfaces, n -> true, base);
        var test = unique(p.code(condition).methods, m -> m.desc.equals(actual) && (m.access & ACC_ABSTRACT) != 0, base);
        var selector = unique(p.facts().calls(condition, test.name, actual), call -> call.method().desc.equals(actual), base);
        names.bind(base + "KeyValueCondition", key);
        names.bind(base + "Condition", condition);
        names.bind(base + "Selector", selector.owner());
        names.bind(base + "Condition", "getPredicate", desc, test.name);
        names.bind(base + "Selector", "getPredicate", desc, selector.method().name);
    }

    /** The owner builds an immutable state list from every combination of its named properties. */
    static String states(Program p) {
        String collect = "com/google/common/collect/";
        var maps = p.facts().users(collect + "ImmutableMap", "copyOf");
        var lists = p.facts().users(collect + "ImmutableList", "copyOf");
        return unique(p.facts().users(collect + "Maps", "newLinkedHashMap"), name -> maps.contains(name) && lists.contains(name)
            && p.code(name).fields.stream().filter(f -> (f.access & ACC_STATIC) == 0).count() == 3
            && p.code(name).methods.stream().anyMatch(m -> m.name.equals("<init>")
                && (m.desc.endsWith("Ljava/util/Map;)V") || m.desc.contains(";[L"))), "StateDefinition");
    }

    private static boolean declares(Program p, String type, String desc) {
        return p.code(type).methods.stream().anyMatch(m -> m.desc.equals(desc));
    }
}
