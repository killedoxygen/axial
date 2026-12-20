package axial;

import org.objectweb.asm.tree.*;
import static axial.Resources.*;
import static org.objectweb.asm.Opcodes.*;

/** Only a successful completion callback may arm the shorter first transition. */
final class Presentation {
    private static final String SCREENS = "net/minecraft/client/gui/screens/";
    private static final String RELOAD = "net/minecraft/server/packs/resources/ReloadInstance";

    static String splash(Contracts c) {
        String overlay = SCREENS + "LoadingOverlay";
        var overrides = c.inputs.types().stream().filter(n -> n.endsWith("LoadingOverlay"))
            .filter(n -> c.names.type(overlay).equals(c.inputs.node(n).superName)).toList();
        expect(overrides.size() <= 1, overlay);
        String owner = overrides.isEmpty() ? overlay : overrides.get(0);
        String flag = "axial$initial";
        ClassNode type = c.replace(owner);
        var fade = overrides.isEmpty() ? c.field(owner, "fadeIn", ACC_PRIVATE | ACC_FINAL, "Z") : null;
        if (fade == null) {
            // The early-display subclass owns the initial screen only.
            expect(type.fields.stream().anyMatch(f -> f.desc.endsWith("/earlydisplay/DisplayWindow;")), owner);
        }
        int flags = ACC_PUBLIC;
        var query = c.names.symbol(RELOAD, "isDone", "()Z");
        if (c.type(RELOAD).methods.stream().anyMatch(m -> m.name.equals(query.name())
                && m.desc.equals(query.descriptor()) && (m.access & ACC_ABSTRACT) != 0)) flags |= ACC_ABSTRACT;
        var done = c.method(RELOAD, "isDone", flags, "()Z");
        var check = c.method(RELOAD, "checkExceptions", flags, "()V");
        expect(type.fields.stream().noneMatch(f -> f.name.equals(flag)), owner);
        type.fields.add(new FieldNode(ACC_PRIVATE | ACC_SYNTHETIC, flag, "Z", null, null));
        int timers = 0, successes = 0;
        for (var method : type.methods) {
            var code = method.instructions;
            int stage = 0;
            for (var node : code.toArray()) {
                if (node instanceof LdcInsnNode constant && constant.cst.equals(1000f)
                        && node.getNext().getOpcode() == FDIV && node.getPrevious().getOpcode() == L2F) {
                    code.insertBefore(node, new VarInsnNode(ALOAD, 0));
                    code.insertBefore(node, new FieldInsnNode(GETFIELD, type.name, flag, "Z"));
                    code.set(node, helper("Presentation", "exit", "(Z)F"));
                    timers++;
                }
                if (!(node instanceof MethodInsnNode call)) continue;
                if (call.owner.equals(c.names.type(RELOAD))) {
                    if (call.name.equals(done.name()) && call.desc.equals(done.descriptor())
                            && call.getNext().getOpcode() == IFEQ) stage = 1;
                    if (stage == 1 && call.name.equals(check.name()) && call.desc.equals(check.descriptor())) stage = 2;
                }
                if (stage != 2 || !completion(c, owner, call)) continue;
                var armed = new InsnList();
                armed.add(new VarInsnNode(ALOAD, 0));
                if (fade == null) armed.add(new InsnNode(ICONST_0));
                else {
                    armed.add(new VarInsnNode(ALOAD, 0));
                    armed.add(new FieldInsnNode(GETFIELD, type.name, fade.name(), "Z"));
                }
                armed.add(helper("Presentation", "complete", "(Z)Z"));
                armed.add(new FieldInsnNode(PUTFIELD, type.name, flag, "Z"));
                code.insert(call, armed);
                successes++;
            }
        }
        expect(timers == 1 && successes == 1, owner);
        return "successful_first_exit";
    }

    private static boolean completion(Contracts c, String owner, MethodInsnNode call) {
        if (call.owner.equals("java/lang/Runnable") && call.name.equals("run") && call.desc.equals("()V")) {
            var callback = c.field(owner, "onFinish", ACC_PRIVATE | ACC_FINAL, "Ljava/lang/Runnable;");
            return call.getPrevious() instanceof FieldInsnNode field && field.getOpcode() == GETFIELD
                && field.owner.equals(c.names.type(owner)) && field.name.equals(callback.name());
        }
        if (!call.owner.equals("java/util/function/Consumer") || !call.name.equals("accept")
                || !(call.getPrevious() instanceof MethodInsnNode empty) || !empty.owner.equals("java/util/Optional")
                || !empty.name.equals("empty")) return false;
        var next = call.getNext();
        while (next instanceof LabelNode) next = next.getNext();
        return next != null && next.getOpcode() == GOTO;
    }

    static String title(Contracts c) {
        String owner = SCREENS + "TitleScreen";
        int timers = 0;
        for (var method : c.replace(owner).methods) {
            for (var node : method.instructions.toArray()) {
                if (!(node instanceof LdcInsnNode scale) || !(scale.cst.equals(2000f) || scale.cst.equals(1000f))
                        || node.getNext().getOpcode() != FDIV || node.getPrevious().getOpcode() != L2F
                        || node.getPrevious().getPrevious().getOpcode() != LSUB) continue;
                method.instructions.insert(node, helper("Presentation", "title", "(F)F"));
                timers++;
            }
        }
        expect(timers == 1, owner);
        return "initial_title";
    }
}
