package axial;

import java.util.ArrayList;
import java.util.List;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;

/** Reschedule the initial prepare phase only. The render thread still owns apply and completion. */
final class InitialReload {
    static void schedule(InsnList code) {
        AbstractInsnNode profile = next(code.getFirst(), PUTFIELD, "profileKeyPairManager");
        AbstractInsnNode narrator = next(profile, GETFIELD, "narrator");
        AbstractInsnNode off = next(narrator, GETSTATIC, "OFF");
        AbstractInsnNode check = next(off, INVOKEVIRTUAL, "checkStatus");
        AbstractInsnNode reporting = next(check, PUTFIELD, "reportingContext");
        AbstractInsnNode textures = next(reporting, INVOKEVIRTUAL, "registerPanoramaTextures");
        AbstractInsnNode screen = next(textures, INVOKEVIRTUAL, "setScreen");
        MethodInsnNode packs = (MethodInsnNode) next(screen, INVOKEVIRTUAL, "openAllSelected");
        MethodInsnNode reload = (MethodInsnNode) next(packs, INVOKEVIRTUAL, "createReload");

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

    private static VarInsnNode store(MethodInsnNode call, int slot) {
        AbstractInsnNode next = call.getNext();
        if (next.getOpcode() != ASTORE || ((VarInsnNode) next).var != slot)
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
