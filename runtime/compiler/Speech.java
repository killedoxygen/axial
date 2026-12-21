package axial;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;
import static axial.Resources.*;

final class Speech {
    private static final String API = "com/mojang/text2speech/Narrator";
    private static final String FACTORY = "()L" + API + ";";

    static String resolve(Contracts c) {
        String owner = "net/minecraft/client/GameNarrator";
        String mode = "net/minecraft/client/NarratorStatus";
        var type = c.replace(owner);
        var current = c.method(owner, "getStatus", ACC_PRIVATE, "()L" + mode + ";");
        var off = c.field(mode, "OFF", ACC_PUBLIC | ACC_STATIC | ACC_FINAL, "L" + mode + ";");
        var init = c.method(owner, "<init>", ACC_PUBLIC, "(Lnet/minecraft/client/Minecraft;)V");
        var status = c.method(owner, "checkStatus", ACC_PUBLIC, "(Z)V");
        c.calls(owner, status, owner, c.method(owner, "isActive", ACC_PUBLIC, "()Z"));
        var api = c.type(API);
        expect((api.access & ACC_INTERFACE) != 0 && api.methods.stream()
            .filter(m -> (m.access & ACC_ABSTRACT) != 0).count() == 3, API);
        c.method(API, "active", ACC_PUBLIC, "()Z");
        c.method(API, "clear", ACC_PUBLIC | ACC_ABSTRACT, "()V");
        c.method(API, "destroy", ACC_PUBLIC | ACC_ABSTRACT, "()V");
        c.method(API, "say", ACC_PUBLIC | ACC_ABSTRACT, "(Ljava/lang/String;Z)V", "(Ljava/lang/String;ZF)V");
        c.calls(owner, init, API, c.method(API, "getNarrator", ACC_PUBLIC | ACC_STATIC, FACTORY));
        // checkStatus(true) queries availability synchronously before opening packs.
        var code = method(type, init).instructions;
        int matches = 0;
        for (var node : code.toArray()) {
            if (!(node instanceof MethodInsnNode call) || !call.owner.equals(API)
                    || !call.name.equals("getNarrator") || !call.desc.equals(FACTORY)) continue;
            code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKEVIRTUAL, type.name, current.name(), current.descriptor(), false)));
            code.insertBefore(call, new FieldInsnNode(GETSTATIC, c.names.type(mode), off.name(), off.descriptor()));
            code.set(call, helper("Speech", "create", "(" + HANDLE + "Ljava/lang/Object;)L" + API + ";"));
            matches++;
        }
        expect(matches == 1, owner);
        return "on_first_request";
    }

    // Only the automatic narration path can skip the availability query. The
    // hotkey, accessibility screens, startup prompt and diagnostics need the device.
    static String screen(Contracts c) {
        String owner = "net/minecraft/client/gui/screens/Screen", voice = "net/minecraft/client/GameNarrator";
        var type = c.replace(owner);
        var query = c.method(owner, "shouldRunNarration", ACC_PRIVATE, "()Z");
        var active = c.method(voice, "isActive", ACC_PUBLIC, "()Z");
        c.calls(owner, query, voice, active);
        var code = method(type, query).instructions;
        int reads = 0;
        for (var node : code.toArray()) {
            if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKEVIRTUAL
                    || !call.owner.equals(c.names.type(voice)) || !call.name.equals(active.name())
                    || !call.desc.equals(active.descriptor())) continue;
            code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKEVIRTUAL, call.owner, call.name, call.desc, false)));
            code.set(call, helper("Speech", "automatic", "(Ljava/lang/Object;" + HANDLE + ")Z"));
            reads++;
        }
        expect(reads == 1, owner);
        return "automatic_narration";
    }

    static byte[] bind(Inputs inputs, byte[] bytes) {
        var type = new ClassNode();
        new ClassReader(bytes).accept(type, 0);
        var api = inputs.node(API);
        if (inputs.discovery != null && api.methods.stream().anyMatch(m ->
                m.name.equals("say") && m.desc.equals("(Ljava/lang/String;)V"))) {
            var say = Discovery.unique(type.methods, m -> m.name.equals("say")
                && m.desc.equals("(Ljava/lang/String;Z)V"), API);
            say.desc = "(Ljava/lang/String;)V";
            for (var node : say.instructions.toArray()) {
                if (node.getOpcode() == ILOAD) say.instructions.remove(node);
                if (node instanceof MethodInsnNode call && call.owner.equals(API) && call.name.equals("say"))
                    call.desc = say.desc;
            }
            type.methods.removeIf(m -> m.name.equals("destroy"));
        }
        type.methods.removeIf(m -> m.name.equals("say") && api.methods.stream()
            .noneMatch(a -> a.name.equals(m.name) && a.desc.equals(m.desc)));
        var writer = new ClassWriter(0);
        type.accept(writer);
        return writer.toByteArray();
    }
}
