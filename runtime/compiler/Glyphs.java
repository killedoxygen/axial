package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/** Font providers keep their own glyph tables. */
final class Glyphs {
    private static final String INTS = "it/unimi/dsi/fastutil/ints/", SET = INTS + "IntSet", KEYS = "()L" + SET + ";";

    /** A table answers each valid digit. Any other character still reaches the original switch and its error. */
    static final Pass DIGITS = new Edges("glyph_digits", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var decode : p.facts().declared("(IB)I")) {
            var body = p.method(decode);
            if ((body.access & ACC_STATIC) == 0) continue;
            var start = Flow.entry(body);
            var flow = p.flow(decode.owner(), body);
            // The whole method is one choice on an argument.
            for (var node : body.instructions)
                if (node instanceof TableSwitchInsnNode digits && digits.min == '0' && digits.max == 'F'
                        && flow.start(digits) == start && flow.source(digits, 0).isEmpty())
                    sites.add(new Pass.Site(decode.owner(), List.of(new Program.Point(decode.owner(), body, start)), List.of()));
        }
        return sites;
    }, (site, e) -> {
        var start = site.points().get(0);
        var other = new LabelNode();
        e.before(start, e.parameter(start, 1), Edit.helper("Glyphs", "digit", "(B)I"), new InsnNode(DUP),
            new JumpInsnNode(IFLT, other), new InsnNode(IRETURN), other, new InsnNode(POP));
    });

    /** The older reader writes the name of a page for each of its 256 characters. The page keeps it. Points: the start and the return. */
    static final Pass PAGES = new Edges("glyph_pages", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String type : p.facts().literal("%02x")) for (var method : p.code(type).methods) {
            if ((method.access & ACC_STATIC) != 0 || !method.desc.matches("\\([CI]\\)L[^;]+;")) continue;
            var code = Flow.code(method);
            var last = code.get(code.size() - 1);
            // The name depends on the number of the page and on state that never changes.
            boolean page = code.stream().anyMatch(node -> node instanceof LdcInsnNode text && text.cst.equals("%02x"))
                && code.stream().filter(node -> node instanceof VarInsnNode load && load.getOpcode() == ILOAD).allMatch(node ->
                    node.getNext() instanceof IntInsnNode size && size.operand == 256 && size.getNext().getOpcode() == IDIV);
            boolean plain = code.stream().noneMatch(node -> node instanceof JumpInsnNode || node.getOpcode() == PUTFIELD
                || node instanceof FieldInsnNode field && !field.owner.equals("java/util/Locale") && p.code(field.owner).fields.stream().noneMatch(own -> own.name.equals(field.name) && (own.access & ACC_FINAL) != 0));
            if (page && plain && last.getOpcode() == ARETURN)
                sites.add(new Pass.Site(type, List.of(new Program.Point(type, method, Flow.entry(method)), new Program.Point(type, method, last)), List.of()));
        }
        return sites;
    }, (site, e) -> {
        var start = site.points().get(0);
        var end = site.points().get(1);
        String list = "[Ljava/lang/Object;", name = "Ljava/lang/Object;";
        var pages = e.field("axial$pages", list);
        var other = new LabelNode();
        e.before(start, new VarInsnNode(ALOAD, 0), e.get(pages), e.parameter(start, 0), Edit.helper("Glyphs", "page", "(" + list + "I)" + name), new InsnNode(DUP),
            new JumpInsnNode(IFNULL, other), new TypeInsnNode(CHECKCAST, Type.getReturnType(start.method().desc).getInternalName()), new InsnNode(ARETURN), other, new InsnNode(POP));
        e.before(end, new InsnNode(DUP), new VarInsnNode(ALOAD, 0), new InsnNode(DUP_X1), e.get(pages), e.parameter(end, 0),
            Edit.helper("Glyphs", "keep", "(" + name + list + "I)" + list), e.put(pages));
    });

    /**
     * Points: the last list change before the game asks every provider for every glyph.
     * Symbols: the provider types that only look glyphs up, then the way from an entry to its provider.
     */
    static final Pass WARMUP = new Edges("glyph_warmup", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var visit : p.facts().calls(SET, "forEach", "(L" + INTS + "IntConsumer;)V")) {
            var flow = p.flow(visit);
            var glyphs = flow.definition(visit.at(), 0);
            if (!visit.method().desc.matches("\\(Ljava/util/List;L[^;]+;\\)V") || glyphs == null || glyphs.getOpcode() != NEW) continue;
            var add = unique(visit.method().instructions, node -> Facts.is(node, "java/util/List", "add", "(ILjava/lang/Object;)V"), "fallback");
            var merge = unique(flow.uses(glyphs), node -> Facts.is(node, SET, "addAll", "(L" + INTS + "IntCollection;)Z"), "glyphs");
            if (!flow.owns(add) || !(flow.definition(merge, 1) instanceof MethodInsnNode supported) || !supported.desc.equals(KEYS)) continue;
            String provider = supported.owner;
            var symbols = new ArrayList<Symbol>();
            for (String type : p.facts().implementors(provider)) for (var method : p.code(type).methods)
                if (method.desc.equals(KEYS) && loaded(p, type)) symbols.add(new Symbol(type, method.name, method.desc));
            if (flow.definition(supported, 0) instanceof MethodInsnNode unwrap && p.game(unwrap.owner))
                symbols.add(Symbol.of(unwrap));
            sites.add(new Pass.Site(visit.owner(), List.of(new Program.Point(visit.owner(), visit.method(), add)), symbols));
        }
        return sites;
    }, (site, e) -> {
        var add = site.points().get(0);
        var symbols = site.symbols();
        var last = symbols.get(symbols.size() - 1);
        boolean wrapped = !last.descriptor().equals(KEYS);
        var added = new ArrayList<AbstractInsnNode>(List.of(e.parameter(add, 0),
            wrapped ? new LdcInsnNode(Edit.handle(e.call(last))) : new InsnNode(ACONST_NULL)));
        added.addAll(List.of(e.types(symbols.subList(0, symbols.size() - (wrapped ? 1 : 0)).stream().map(Symbol::owner).toList())));
        var ask = new LabelNode();
        added.addAll(List.of(Edit.helper("Glyphs", "loaded", "(Ljava/util/List;" + Edit.HANDLE + "[Ljava/lang/Class;)Z"),
            new JumpInsnNode(IFEQ, ask), new InsnNode(RETURN), ask));
        e.after(add, added.toArray(AbstractInsnNode[]::new));
    });

    // Vector fonts rasterize through a native library, so asking for a glyph prepares it.
    private static boolean loaded(Program p, String type) {
        for (var method : p.code(type).methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.owner.startsWith("org/lwjgl/")) return false;
        return true;
    }
}
