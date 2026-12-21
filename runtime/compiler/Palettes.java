package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/** The original method names every type that a section can hold. Its own data flow tells them apart. */
final class Palettes {
    private static final String FIELDS = "(Ljava/util/List;Ljava/util/Optional;";

    /** The helper answers for a section that it can translate word by word. Null leaves the original to run. */
    static final Pass PACK = new Edges("palette_storage", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String owner : p.facts().literal("Missing values for non-zero storage")) for (var method : p.code(owner).methods) {
            var result = Type.getReturnType(method.desc);
            if ((method.access & (ACC_STATIC | ACC_SYNTHETIC)) == 0 && result.getSort() == Type.OBJECT && p.game(result.getInternalName())
                    && p.code(result.getInternalName()).methods.stream().anyMatch(m -> m.name.equals("<init>") && m.desc.startsWith(FIELDS)))
                sites.add(pack(p, owner, method, result.getInternalName()));
        }
        return sites;
    }, (site, e) -> {
        e.link(site.template());
        var start = site.points().get(0);
        var arguments = Type.getArgumentTypes(start.method().desc);
        String result = Type.getReturnType(start.method().desc).getDescriptor();
        var original = new LabelNode();
        boolean registry = arguments.length == 2;
        e.before(start, new VarInsnNode(ALOAD, 0), e.parameter(start, arguments.length - 1),
            registry ? e.parameter(start, 0) : new InsnNode(ACONST_NULL),
            new MethodInsnNode(INVOKESPECIAL, site.owner(), "axial$pack",
                "(" + arguments[arguments.length - 1] + (registry ? arguments[0] : "Ljava/lang/Object;") + ")" + result, false),
            new InsnNode(DUP), new JumpInsnNode(IFNULL, original), new InsnNode(ARETURN), original, new InsnNode(POP));
    });

    private static Pass.Site pack(Program p, String owner, MethodNode method, String result) {
        var flow = p.flow(owner, method);
        var calls = Stream.of(method.instructions.toArray()).filter(MethodInsnNode.class::isInstance).map(MethodInsnNode.class::cast).toList();
        var guards = calls.stream().filter(call -> call.owner.equals(owner) && call.desc.equals("()V")).map(Palettes::symbol).distinct().toList();
        var words = unique(calls, call -> call.name.equals("<init>") && call.desc.equals("(II[I)V"), "storage");
        var values = unique(calls, call -> call.name.equals("<init>") && !call.owner.equals(result) && call != words, "palette");
        var record = unique(calls, call -> call.name.equals("<init>") && call.owner.equals(result), "result");
        int bitsAt = List.of(Type.getArgumentTypes(values.desc)).indexOf(Type.INT_TYPE) + 1;
        var bits = (MethodInsnNode) flow.definition(values, bitsAt);
        var storage = (FieldInsnNode) flow.definition(bits, 0);
        var data = (FieldInsnNode) flow.definition(storage, 0);
        var size = (MethodInsnNode) flow.definition(words, 2);
        var width = (MethodInsnNode) flow.definition(words, 1);
        boolean registry = width.owner.equals(size.owner);
        // Without a registry the strategy answers through a configuration.
        var layout = registry ? width : (MethodInsnNode) flow.definition(width, 0);
        var used = (MethodInsnNode) flow.definition(layout, registry ? 2 : 1);
        String palette = unique(p.code(values.owner).interfaces, p::game, "palette");
        if (guards.size() != 2 || !used.owner.equals(values.owner)) throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, owner);

        var template = new Template(p, owner, "Storage", registry ? "RegistryStorage" : "StrategyStorage")
            .type("Packed", result).type("Data", data.owner.equals(owner) ? Type.getType(data.desc).getInternalName() : data.owner)
            .type("Strategy", size.owner).type("IdMap", registry ? Type.getArgumentTypes(method.desc)[0].getInternalName() : "java/lang/Object")
            .type("Configuration", width.owner).type("BitStorage", bits.owner).type("Palette", palette)
            .type("SimpleStorage", words.owner).type("ZeroStorage", constant(p, bits.owner, symbol(bits), ICONST_0))
            .type("HashPalette", values.owner).type("SinglePalette", constant(p, palette, symbol(used), ICONST_1))
            .type("LinearPalette", unique(p.facts().implementors(palette), type -> p.code(type).fields.stream()
                .anyMatch(f -> f.desc.equals("[Ljava/lang/Object;")), "linear"))
            .member("acquire", guards.get(0)).member("release", guards.get(1))
            .member("data", new Names.Symbol(data.owner, data.name, data.desc)).member("strategy", p.only(owner, "L" + size.owner + ";"))
            .member("Data.storage", new Names.Symbol(storage.owner, storage.name, storage.desc))
            .member("Data.palette", p.only(storage.owner, "L" + palette + ";"))
            .member("BitStorage.getBits", symbol(bits)).member("BitStorage.getRaw", p.only(bits.owner, "()[J"))
            .member("Palette.valueFor", p.only(palette, "(I)Ljava/lang/Object;"))
            .member("Strategy.size", symbol(size)).member(registry ? "Strategy.width" : "Strategy.configuration", symbol(layout))
            .member("Configuration.width", symbol(width)).member("Packed.<init>", symbol(record));
        return new Pass.Site(owner, List.of(new Program.Point(owner, method, Flow.entry(method))), List.of(), template);
    }

    /** The implementation whose answer never changes. */
    private static String constant(Program p, String api, Names.Symbol method, int opcode) {
        return unique(p.facts().implementors(api), type -> p.code(type).methods.stream().anyMatch(m -> m.name.equals(method.name())
            && m.desc.equals(method.descriptor()) && Flow.entry(m).getOpcode() == opcode), api);
    }

    private static Names.Symbol symbol(MethodInsnNode call) { return new Names.Symbol(call.owner, call.name, call.desc); }
}
