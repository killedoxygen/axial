package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/** Font providers keep their own glyph tables. */
final class Glyphs {
    private static final String INTS = "it/unimi/dsi/fastutil/ints/", SET = INTS + "IntSet", KEYS = "()L" + SET + ";", BYTES = "Lit/unimi/dsi/fastutil/bytes/ByteList;";

    /**
     * The font of all characters is a text of several megabytes, which the game takes one byte at a time. Points: the
     * entry of that method. The template needs what it makes of a line of each length.
     */
    static final Pass UNICODE = new Edges("unicode_font", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var read : p.facts().shaped("\\(Ljava/io/InputStream;L[^;]+;\\)V")) {
            var body = p.method(read);
            var lines = new HashMap<Integer, MethodInsnNode>();
            var steps = new ArrayList<Symbol>(List.of(read));
            MethodInsnNode accept = null;
            for (var node : body.instructions) {
                if (node instanceof LookupSwitchInsnNode lengths) for (int i = 0; i < lengths.keys.size(); i++)
                    if (call(lengths.labels.get(i)) instanceof MethodInsnNode line && line.desc.matches("\\(I" + BYTES + "\\)L[^;]+;")) lines.put(lengths.keys.get(i), line);
                if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKEINTERFACE && read.descriptor().contains("L" + call.owner + ";")) accept = call;
                if (node instanceof MethodInsnNode call && call.owner.equals(read.owner())) steps.add(Symbol.of(call));
            }
            if (accept == null || !lines.keySet().equals(Set.of(32, 64, 96, 128)) || (body.access & ACC_STATIC) == 0) continue;
            for (var line : lines.values()) {
                steps.add(Symbol.of(line));
                for (var node : p.method(Symbol.of(line)).instructions) if (node instanceof MethodInsnNode call && call.owner.equals(read.owner())) steps.add(Symbol.of(call));
            }
            var template = new Template(p, read.owner(), "Unihex").type("Reader", accept.owner).member("Reader.accept", Symbol.of(accept))
                .type("Picture", Type.getArgumentTypes(accept.desc)[1].getInternalName());
            Map.of("Narrow", "[B", "Wide", "[S", "Broad", "[II").forEach((name, rows) -> {
                String type = lines.get(name.equals("Narrow") ? 32 : name.equals("Wide") ? 64 : 96).owner;
                template.type(name, type).member(name + ".<init>", new Symbol(type, "<init>", "(" + rows + ")V"));
            });
            sites.add(new Pass.Site(read.owner(), List.of(new Program.Point(read.owner(), body, Flow.entry(body))), steps.stream().distinct().toList(), template));
        }
        return sites;
    }, (site, e) -> {
        e.link(site.template());
        var start = site.points().get(0);
        var own = new LabelNode();
        e.enter(start, new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, 1),
            new MethodInsnNode(INVOKESTATIC, site.owner(), "axial$unicode", start.method().desc.replace(")V", ")Ljava/io/InputStream;"), false),
            new InsnNode(DUP), new VarInsnNode(ASTORE, 0), new JumpInsnNode(IFNONNULL, own), new InsnNode(RETURN), own);
    });

    private static AbstractInsnNode call(AbstractInsnNode from) {
        while (from != null && !(from instanceof MethodInsnNode)) from = from.getNext();
        return from;
    }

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

    /**
     * Each font sorts all its glyphs by width, and notes on the way which providers it needs. Points: the walk, the question
     * for the glyphs of a provider and every use of the sorted glyphs elsewhere. Symbols: their field, the question, the
     * look at one glyph, the walk's step and the provider types that only look glyphs up.
     */
    static final Pass SORTED = new Edges("sorted_glyphs", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var visit : p.facts().calls(SET, "forEach", "(L" + INTS + "IntConsumer;)V")) {
            if (!(p.flow(visit).definition(visit.at(), 1) instanceof InvokeDynamicInsnNode step) || !(step.bsmArgs[1] instanceof Handle target) || !target.getOwner().equals(visit.owner())
                || !step.desc.startsWith("(L" + visit.owner() + ";Ljava/util/List;Ljava/util/Set;)")) continue;
            var each = new Symbol(target.getOwner(), target.getName(), target.getDesc());
            var supported = (MethodInsnNode) unique(visit.method().instructions, node -> node instanceof MethodInsnNode call && call.desc.equals(KEYS) && p.game(call.owner), "glyphs");
            var glyph = (MethodInsnNode) unique(p.method(each).instructions, node -> node instanceof MethodInsnNode call && call.owner.equals(supported.owner), "glyph");
            var sorted = Symbol.of((FieldInsnNode) unique(p.method(each).instructions, node -> node instanceof FieldInsnNode field && field.desc.equals("L" + INTS + "Int2ObjectMap;"), "widths"));
            if (!glyph.desc.matches("\\(I\\)L[^;]+;") || !p.facts().users(sorted.owner() + "." + sorted.name() + sorted.descriptor()).equals(Set.of(visit.owner()))) continue;
            var points = new ArrayList<>(List.of(visit, new Program.Point(visit.owner(), visit.method(), supported)));
            for (var method : p.code(visit.owner()).methods) if (method != p.method(each)) for (var node : method.instructions)
                if (node instanceof FieldInsnNode read && read.getOpcode() == GETFIELD && Symbol.of(read).equals(sorted)) points.add(new Program.Point(visit.owner(), method, read));
            var symbols = new ArrayList<>(List.of(sorted, Symbol.of(supported), Symbol.of(glyph), each));
            for (String type : p.facts().implementors(supported.owner)) for (var method : p.code(type).methods)
                if (method.desc.equals(KEYS) && loaded(p, type) && looks(p, new Symbol(type, glyph.name, glyph.desc))) symbols.add(new Symbol(type, method.name, method.desc));
            sites.add(new Pass.Site(visit.owner(), points, symbols));
        }
        return sites;
    }, (site, e) -> {
        String task = "Ljava/util/concurrent/FutureTask;";
        var visit = site.points().get(0);
        var symbols = site.symbols();
        var working = e.field("axial$sorted", task);
        // The step was made from this font, its providers and those in use.
        AbstractInsnNode used = visit.at().getPrevious().getPrevious(), providers = used.getPrevious();
        var added = new ArrayList<AbstractInsnNode>(List.of(used(providers), used(used), new LdcInsnNode(Edit.handle(e.call(symbols.get(1)))), new LdcInsnNode(Edit.handle(e.call(symbols.get(2))))));
        added.addAll(List.of(e.types(symbols.subList(4, symbols.size()).stream().map(Symbol::owner).toList())));
        added.addAll(List.of(new LdcInsnNode(Edit.handle((MethodInsnNode) visit.at())), Edit.helper("Glyphs", "sort", "(Ljava/lang/Object;Ljava/lang/Object;Ljava/util/List;Ljava/util/Set;"
            + Edit.HANDLE.repeat(2) + "[Ljava/lang/Class;" + Edit.HANDLE + ")" + task), new VarInsnNode(ALOAD, 0), new InsnNode(SWAP), e.put(working)));
        e.replace(visit, added.toArray(AbstractInsnNode[]::new));
        e.wrap(site.points().get(1), "Glyphs", "supported");
        for (var read : site.points().subList(2, site.points().size()))
            e.after(read, new VarInsnNode(ALOAD, 0), e.get(working), Edit.helper("Threads", "join", "(" + task + ")V"));
    });

    private static AbstractInsnNode used(AbstractInsnNode load) {
        if (load instanceof VarInsnNode local && local.getOpcode() == ALOAD) return new VarInsnNode(ALOAD, local.var);
        throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, "providers");
    }

    /** Older clients read the picture of a page with its first glyph, which two threads must not do at once. */
    private static boolean looks(Program p, Symbol glyph) {
        for (var method : p.code(glyph.owner()).methods) if (method.name.equals(glyph.name()) && method.desc.equals(glyph.descriptor())) {
            for (var node : method.instructions)
                if (node instanceof InvokeDynamicInsnNode || node.getOpcode() == PUTFIELD || node instanceof MethodInsnNode call && call.name.startsWith("put")) return false;
            return true;
        }
        return false;
    }

    // Vector fonts rasterize through a native library, so asking for a glyph prepares it.
    private static boolean loaded(Program p, String type) {
        for (var method : p.code(type).methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && call.owner.startsWith("org/lwjgl/")) return false;
        return true;
    }
}
