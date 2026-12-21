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
            var symbols = new ArrayList<Names.Symbol>();
            for (String type : p.facts().implementors(provider)) for (var method : p.code(type).methods)
                if (method.desc.equals(KEYS) && loaded(p, type)) symbols.add(new Names.Symbol(type, method.name, method.desc));
            if (flow.definition(supported, 0) instanceof MethodInsnNode unwrap && p.game(unwrap.owner))
                symbols.add(new Names.Symbol(unwrap.owner, unwrap.name, unwrap.desc));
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
        added.addAll(List.of(e.types(symbols.subList(0, symbols.size() - (wrapped ? 1 : 0)).stream().map(Names.Symbol::owner).toList())));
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
