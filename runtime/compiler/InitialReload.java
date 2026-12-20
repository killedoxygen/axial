package axial;

import java.util.ArrayList;
import java.util.List;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;

/** Reschedule the initial prepare phase only. The render thread still owns apply and completion. */
final class InitialReload {
    private static final String CLIENT = "net/minecraft/client/";
    private static final String GAME = CLIENT + "Minecraft";
    private static final String PACK = "net/minecraft/server/packs/";

    static String resolve(Contracts c) {
        ClassNode game = c.replace(GAME);
        var ctor = c.method(GAME, "<init>", ACC_PUBLIC, "(L" + CLIENT + "main/GameConfig;)V");
        c.method(CLIENT + "GameNarrator", "checkStatus", ACC_PUBLIC, "(Z)V");
        c.method(CLIENT + "Options", "narrator", ACC_PUBLIC, "()L" + CLIENT + "OptionInstance;");
        c.field(CLIENT + "NarratorStatus", "OFF", ACC_PUBLIC | ACC_STATIC | ACC_FINAL, "L" + CLIENT + "NarratorStatus;");
        c.method(PACK + "repository/PackRepository", "openAllSelected", ACC_PUBLIC, "()Ljava/util/List;");
        c.method(PACK + "resources/ReloadableResourceManager", "createReload", ACC_PUBLIC,
            "(Ljava/util/concurrent/Executor;Ljava/util/concurrent/Executor;Ljava/util/concurrent/CompletableFuture;Ljava/util/List;)L"
            + PACK + "resources/ReloadInstance;");
        // Preserve the expanded frame for the title and accessibility branches.
        var expanded = new ClassNode();
        new org.objectweb.asm.ClassReader(c.inputs.definition(game.name).bytes()).accept(expanded,
            org.objectweb.asm.ClassReader.EXPAND_FRAMES | org.objectweb.asm.ClassReader.SKIP_DEBUG);
        MethodNode init = Resources.method(expanded, ctor);
        try {
            schedule(c.names, init.instructions);
        } catch (IllegalStateException | ClassCastException incompatible) {
            throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, GAME);
        }
        game.methods.set(game.methods.indexOf(Resources.method(game, ctor)), init);
        return "narration_off";
    }

    private static void schedule(Names names, InsnList code) {
        AbstractInsnNode profile = field(code.getFirst(), PUTFIELD, names, GAME, "profileKeyPairManager", CLIENT + "multiplayer/ProfileKeyPairManager");
        AbstractInsnNode narrator = field(profile, GETFIELD, names, GAME, "narrator", CLIENT + "GameNarrator");
        AbstractInsnNode off = field(narrator, GETSTATIC, names, CLIENT + "NarratorStatus", "OFF", CLIENT + "NarratorStatus");
        AbstractInsnNode check = call(off, names, CLIENT + "GameNarrator", "checkStatus", "(Z)V");
        AbstractInsnNode reporting = field(check, PUTFIELD, names, GAME, "reportingContext", CLIENT + "multiplayer/chat/report/ReportingContext");
        AbstractInsnNode textures = find(reporting, names, CLIENT + "gui/screens/LoadingOverlay", "registerTextures", "(L" + GAME + ";)V");
        if (textures == null) textures = next(reporting, INVOKEVIRTUAL, "registerPanoramaTextures");
        MethodInsnNode packs = call(textures, names, PACK + "repository/PackRepository", "openAllSelected", "()Ljava/util/List;");
        AbstractInsnNode screen = packs.getPrevious().getPrevious().getPrevious();
        if (screen != textures && (!(screen instanceof MethodInsnNode call) || !(call.owner.equals(names.type(GAME)) || call.owner.equals(CLIENT + "gui/Gui"))
                || !call.desc.equals(names.descriptor("(L" + CLIENT + "gui/screens/Screen;)V"))))
            throw new IllegalStateException("Unexpected screen");
        MethodInsnNode reload = call(packs, names, PACK + "resources/ReloadableResourceManager", "createReload",
            "(Ljava/util/concurrent/Executor;Ljava/util/concurrent/Executor;Ljava/util/concurrent/CompletableFuture;Ljava/util/List;)L"
            + PACK + "resources/ReloadInstance;");

        // The two branches share the existing constructor locals. Only the pack
        // list and the reload handle are live additions at the join.
        FrameNode status = (FrameNode) next(off, -1, null);
        List<Object> locals = new ArrayList<>(status.local);
        VarInsnNode end = store(reload, locals.size() + 1);
        store(packs, locals.size());
        LabelNode original = new LabelNode();
        LabelNode ready = new LabelNode();
        InsnList early = new InsnList();

        // When narration is enabled, preserve the original error prompt before
        // opening any packs. Otherwise keep native speech setup on this thread
        // while Minecraft's own executor prepares the registered resources.
        copy(early, narrator, off);
        early.add(new JumpInsnNode(IF_ACMPNE, original));
        copy(early, reporting, textures);
        copy(early, screen, end);
        copy(early, profile, narrator);
        early.add(new InsnNode(ICONST_0));
        early.add(check.clone(null));
        List<Object> readyLocals = new ArrayList<>(locals);
        readyLocals.add(Type.getReturnType(packs.desc).getInternalName());
        readyLocals.add(Type.getReturnType(reload.desc).getInternalName());
        InsnList fallback = new InsnList();
        overlapProperties(code, early, fallback, narrator, off, locals, readyLocals);
        copy(early, check, reporting);
        copy(early, textures, screen);
        early.add(new JumpInsnNode(GOTO, ready));
        early.add(original);
        early.add(new FrameNode(F_NEW, locals.size(), locals.toArray(), 0, null));
        early.add(fallback);
        code.insert(profile, early);
        code.insert(end, ready);
        code.insert(ready, new FrameNode(F_NEW, readyLocals.size(), readyLocals.toArray(), 0, null));
    }

    // These clients first join the user-properties request when constructing
    // the social manager. If it is still pending, let the render thread start
    // the independent reload first. The same constructor performs the join
    // before any screen is installed. No value or completion is synthesized.
    private static void overlapProperties(InsnList code, InsnList early, InsnList fallback,
                                          AbstractInsnNode narrator, AbstractInsnNode off,
                                          List<Object> locals, List<Object> readyLocals) {
        FieldInsnNode remote = null;
        for (AbstractInsnNode node : code) {
            if (node.getOpcode() == PUTFIELD && ((FieldInsnNode) node).name.equals("remoteFriendListUpdateHandler"))
                remote = (FieldInsnNode) node;
        }
        if (remote == null) return;
        FieldInsnNode future = (FieldInsnNode) next(code.getFirst(), PUTFIELD, "userPropertiesFuture");
        FieldInsnNode social = (FieldInsnNode) next(remote, PUTFIELD, "playerSocialManager");
        AbstractInsnNode enabled = next(social, INVOKEVIRTUAL, "isFriendListEnabled");
        JumpInsnNode guard = (JumpInsnNode) enabled.getNext();
        if (guard.getOpcode() != IFEQ) throw new IllegalStateException("Unexpected friends guard");
        AbstractInsnNode start = next(guard, INVOKEVIRTUAL, "start");
        FrameNode after = (FrameNode) next(guard.label, -1, null);
        LabelNode immediate = new LabelNode();
        InsnList pending = new InsnList();
        pending.add(new VarInsnNode(ALOAD, 0));
        pending.add(new FieldInsnNode(GETFIELD, future.owner, future.name, future.desc));
        pending.add(new MethodInsnNode(INVOKEVIRTUAL, "java/util/concurrent/CompletableFuture", "isDone", "()Z", false));
        pending.add(new JumpInsnNode(IFNE, immediate));
        copy(pending, narrator, off);
        pending.add(new JumpInsnNode(IF_ACMPEQ, guard.label));
        pending.add(immediate);
        pending.add(new FrameNode(F_NEW, after.local.size(), after.local.toArray(), 0, null));

        // A setting change during construction must not leave the manager uninitialized.
        finishSocial(early, readyLocals, remote, social, enabled, guard, start);
        finishSocial(fallback, locals, remote, social, enabled, guard, start);
        code.insert(remote, pending);
    }

    private static void finishSocial(InsnList code, List<Object> locals, FieldInsnNode remote,
                                     FieldInsnNode social, AbstractInsnNode enabled,
                                     JumpInsnNode guard, AbstractInsnNode start) {
        LabelNode done = new LabelNode();
        code.add(new VarInsnNode(ALOAD, 0));
        code.add(new FieldInsnNode(GETFIELD, social.owner, social.name, social.desc));
        code.add(new JumpInsnNode(IFNONNULL, done));
        copy(code, remote, enabled);
        code.add(new JumpInsnNode(IFEQ, done));
        copy(code, guard, start);
        code.add(done);
        code.add(new FrameNode(F_NEW, locals.size(), locals.toArray(), 0, null));
    }

    private static FieldInsnNode field(AbstractInsnNode node, int opcode, Names names, String type, String field, String layout) {
        var key = names.symbol(type, field, "L" + layout + ";");
        for (; node != null; node = node.getNext())
            if (node instanceof FieldInsnNode f && f.getOpcode() == opcode && f.owner.equals(key.owner())
                    && f.name.equals(key.name()) && f.desc.equals(key.descriptor())) return f;
        throw new IllegalStateException(field);
    }

    private static MethodInsnNode find(AbstractInsnNode node, Names names, String type, String name, String layout) {
        var key = names.symbol(type, name, layout);
        for (; node != null; node = node.getNext())
            if (node instanceof MethodInsnNode m && m.owner.equals(key.owner()) && m.name.equals(key.name())
                    && m.desc.equals(key.descriptor())) return m;
        return null;
    }

    private static MethodInsnNode call(AbstractInsnNode node, Names names, String type, String name, String layout) {
        var result = find(node, names, type, name, layout);
        if (result == null) throw new IllegalStateException(name);
        return result;
    }

    private static VarInsnNode store(MethodInsnNode call, int slot) {
        AbstractInsnNode next = call.getNext();
        if (next == null || next.getOpcode() != ASTORE || ((VarInsnNode) next).var != slot)
            throw new IllegalStateException("Unexpected reload local");
        return (VarInsnNode) next;
    }

    private static AbstractInsnNode next(AbstractInsnNode node, int opcode, String name) {
        for (; node != null; node = node.getNext()) {
            if (node.getOpcode() != opcode) continue;
            if (node instanceof FrameNode && name == null) return node;
            if (node instanceof FieldInsnNode && ((FieldInsnNode) node).name.equals(name)) return node;
            if (node instanceof MethodInsnNode && ((MethodInsnNode) node).name.equals(name)) return node;
        }
        throw new IllegalStateException("Missing reload step");
    }

    private static void copy(InsnList to, AbstractInsnNode after, AbstractInsnNode through) {
        for (AbstractInsnNode node = after; node != through;) {
            node = node.getNext();
            if (node instanceof FrameNode || node instanceof JumpInsnNode)
                throw new IllegalStateException("Unexpected reload branch");
            if (node.getOpcode() >= 0) to.add(node.clone(null));
        }
    }
}
