package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** The faces of block models, which idle workers bake ahead of the one that owns the models. */
final class Quads {
    private static final String FUNCTION = "Ljava/util/function/Function;", ANY = "Ljava/lang/Object;", MAP = "java/util/Map";

    /**
     * How a model asks for its faces. Elements: how it lists them. Sides, texture, material: from an element to what one
     * face shows. Face: how a face is made. Bake: where that leads to.
     */
    private record Model(Symbol elements, Symbol sides, Symbol texture, Symbol material, Symbol face, Program.Point bake) {
        Type argument(int index) { return Type.getArgumentTypes(face.descriptor())[index]; }
        String state() { return argument(4).getInternalName(); }
        String sprite() { return argument(2).getDescriptor(); }
    }

    private static List<Model> models(Program p) {
        var found = new ArrayList<Model>();
        for (String owner : p.facts().literal("Unable to resolve texture due to")) for (var face : p.code(owner).methods) {
            if ((face.access & ACC_STATIC) == 0 || !face.desc.matches("\\((L[^;]+;){5,6}\\)L[^;]+;")) continue;
            var bakes = Stream.of(face.instructions.toArray()).filter(node -> node.getOpcode() == INVOKEVIRTUAL && p.game(((MethodInsnNode) node).owner)
                && !((MethodInsnNode) node).owner.equals(owner) && ((MethodInsnNode) node).desc.endsWith(face.desc.substring(face.desc.indexOf(')')))).toList();
            var first = p.facts().calls(owner, face.name, face.desc).stream().filter(call -> call.owner().equals(owner) && call.method().desc.contains(FUNCTION)).findFirst().orElse(null);
            if (bakes.size() != 1 || first == null) continue;
            var flow = p.flow(first);
            // Older bakeries name their sprites another way.
            if (!(flow.definition(first.at(), 2) instanceof MethodInsnNode sprite) || !sprite.desc.equals("(" + ANY + ")" + ANY)
                    || !(flow.definition(sprite, 1) instanceof MethodInsnNode material) || !material.owner.equals(owner)
                    || !(flow.definition(first.at(), 1) instanceof MethodInsnNode side)) continue;
            AbstractInsnNode texture = flow.definition(material, 1), sides = flow.definition(side, 0);
            var elements = Stream.of(first.method().instructions.toArray()).filter(node -> node instanceof MethodInsnNode call && call.owner.equals(owner)
                && call.desc.equals("()Ljava/util/List;") && flow.source(call, 0).isEmpty() && flow.dominates(call, first.at())).toList();
            if (reads(texture) && reads(sides) && elements.size() == 1) found.add(new Model(Symbol.of(elements.get(0)), Symbol.of(sides), Symbol.of(texture), Symbol.of(material),
                new Symbol(owner, face.name, face.desc), new Program.Point(owner, face, bakes.get(0))));
        }
        return found;
    }

    private static boolean reads(AbstractInsnNode node) {
        return node instanceof FieldInsnNode field && field.getOpcode() == GETFIELD || node instanceof MethodInsnNode call && call.desc.startsWith("()");
    }

    /** Only with a list of all models. Later bakeries have none and bake on every worker. */
    private static List<Model> ahead(Program p) { return MODELS.match(p).isEmpty() ? List.of() : models(p); }

    /** Points: where a face is made and where a model hands over its elements. Symbols: everything that a helper runs has to be what the match read. */
    static final Pass FACES = Edges.movable("model_faces", ONE, p -> ahead(p).stream().map(model -> {
        var list = p.method(model.elements);
        var returns = Stream.of(list.instructions.toArray()).filter(node -> node.getOpcode() == ARETURN).map(node -> new Program.Point(model.face.owner(), list, node));
        return new Pass.Site(model.face.owner(), Stream.concat(Stream.of(model.bake), returns).toList(), List.of(model.face, model.material));
    }).toList(), (site, e) -> {
        e.wrap(site.points().get(0), "Quads", "face", ((LdcInsnNode) e.reader(site.symbols().get(0))).cst);
        site.points().stream().skip(1).forEach(list -> e.before(list, new VarInsnNode(ALOAD, 0), Edit.helper("Quads", "listed", "(" + ANY + ")V")));
    });

    /** A face changes the texture area of its model until it is done. Points: where it reads that area. It gets one of its own here. */
    static final Pass AREAS = Edges.movable("model_areas", ONE, p -> ahead(p).stream().map(model -> Symbol.of(model.bake.at())).distinct().map(bake -> {
        var method = p.method(bake);
        var size = unique(List.of(method.instructions.toArray()), node -> node.getOpcode() == ARRAYLENGTH && node.getPrevious() instanceof FieldInsnNode area
            && area.desc.equals("[F") && node.getNext() instanceof IntInsnNode create && create.getOpcode() == NEWARRAY, "area");
        var own = p.methods(bake.owner()).stream().filter(m -> m != method && !m.name.startsWith("<")).map(m -> new Symbol(bake.owner(), m.name, m.desc));
        return new Pass.Site(bake.owner(), List.of(new Program.Point(bake.owner(), method, size.getPrevious())),
            Stream.concat(Stream.of(p.only(((FieldInsnNode) size.getPrevious()).owner, "I")), own).toList());
    }).toList(), (site, e) -> {
        var read = site.points().get(0);
        var area = (FieldInsnNode) read.at();
        int slot = ((VarInsnNode) area.getPrevious()).var;
        e.before(read, new VarInsnNode(ASTORE, slot), new TypeInsnNode(NEW, area.owner), new InsnNode(DUP), new VarInsnNode(ALOAD, slot),
            new FieldInsnNode(GETFIELD, area.owner, area.name, area.desc), new MethodInsnNode(INVOKEVIRTUAL, "[F", "clone", "()" + ANY, false), new TypeInsnNode(CHECKCAST, "[F"),
            new VarInsnNode(ALOAD, slot), e.get(site.symbols().get(0)),
            new MethodInsnNode(INVOKESPECIAL, area.owner, "<init>", "([FI)V", false), new InsnNode(DUP), new VarInsnNode(ASTORE, slot), Edit.helper("Quads", "apart", "()V"));
    });

    /**
     * Points: where the bakery takes all of its models to bake them. Symbols: the orientation of a model that nothing
     * turns, all models by name, where the sprites are when that is no parameter, three classes of models and what reads them.
     * The last two are the game's own function that finds a sprite and who hands it in, when it is a parameter. Several threads ask it here.
     */
    static final Pass MODELS = Edges.movable("model_order", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var model : models(p)) for (String turns : p.facts().implementors(model.state())) {
            if (!p.type(turns).parent().equals("java/lang/Enum")) continue;
            for (String owner : p.facts().users(turns + ".")) for (var method : p.code(owner).methods) for (var node : method.instructions) {
                if (!(node instanceof InvokeDynamicInsnNode action) || (method.access & ACC_STATIC) != 0 || action.bsmArgs.length < 2 || !(action.bsmArgs[1] instanceof Handle body)
                        || !body.getOwner().equals(owner)) continue;
                var upright = Stream.of(p.method(new Symbol(owner, body.getName(), body.getDesc())).instructions.toArray())
                    .filter(use -> use.getOpcode() == GETSTATIC && ((FieldInsnNode) use).owner.equals(turns)).map(Symbol::of).findFirst().orElse(null);
                if (upright == null || !(p.flow(owner, method).use(action) instanceof MethodInsnNode each) || !each.name.equals("forEach")) continue;
                var point = each.desc.equals("(Ljava/util/function/BiConsumer;)V") ? each : p.flow(owner, method).definition(each, 0);
                if (point != each && !Facts.is(point, MAP, "keySet", "()Ljava/util/Set;")) continue;
                var symbols = readers(p, owner, method, model);
                if (symbols != null) sites.add(new Pass.Site(owner, List.of(new Program.Point(owner, method, point)), Stream.concat(Stream.of(upright), symbols.stream()).toList()));
            }
        }
        return sites;
    }, (site, e) -> {
        var point = site.points().get(0);
        var symbols = site.symbols();
        boolean given = !symbols.get(2).descriptor().startsWith("L");
        var sprites = symbols.get(symbols.size() - (given ? 3 : 1));
        var added = new ArrayList<AbstractInsnNode>(List.of(e.get(symbols.get(0)), new VarInsnNode(ALOAD, 0), e.get(symbols.get(1))));
        // A field of the bakery or the parameter that looks sprites up.
        if (!given) added.addAll(List.of(new VarInsnNode(ALOAD, 0), e.get(symbols.get(2))));
        else added.add(e.parameter(point, List.of(Type.getArgumentTypes(point.method().desc)).indexOf(Type.getObjectType(sprites.owner()))));
        added.addAll(List.of(e.types(symbols.subList(3, 6).stream().map(Symbol::owner).toList())));
        var readers = symbols.subList(4, symbols.indexOf(sprites) + 1);
        added.addAll(List.of(new IntInsnNode(BIPUSH, readers.size()), new TypeInsnNode(ANEWARRAY, "java/lang/invoke/MethodHandle")));
        for (int i = 0; i < readers.size(); i++) added.addAll(List.of(new InsnNode(DUP), new IntInsnNode(BIPUSH, i), e.reader(readers.get(i)), new InsnNode(AASTORE)));
        added.add(given ? new LdcInsnNode(Type.getObjectType(symbols.get(symbols.size() - 1).owner())) : new InsnNode(ACONST_NULL));
        boolean pairs = ((MethodInsnNode) point.at()).name.equals("forEach");
        added.add(Edit.helper("Quads", pairs ? "each" : "roots", "(L" + MAP + ";" + (pairs ? "Ljava/util/function/BiConsumer;" : "") + ANY + "L" + MAP + ";" + ANY
            + "[Ljava/lang/Class;[" + Edit.HANDLE + "Ljava/lang/Class;" + (pairs ? ")V" : ")Ljava/util/Set;")));
        e.replace(point, added.toArray(AbstractInsnNode[]::new));
    });

    private static List<Symbol> readers(Program p, String bakery, MethodNode method, Model model) {
        String material = Type.getReturnType(model.material.descriptor()).getDescriptor();
        for (var parts : Models.PARTS.match(p)) {
            var many = parts.symbols().get(0);
            for (var node : p.method(many).instructions) {
                if (!(node instanceof MethodInsnNode location) || !location.desc.matches("\\(\\)L(?!java/)[^;]+;") || !p.game(location.owner)
                        || !p.type(location.owner).interfaces().contains(model.state())) continue;
                String name = Type.getReturnType(location.desc).getDescriptor(), root = unique(p.code(many.owner()).interfaces, p::game, "root");
                var find = p.method(p.only(bakery, "(" + name + ")L" + root + ";"));
                var known = Stream.of(find.instructions.toArray()).filter(use -> Facts.is(use, MAP, "containsKey", "(" + ANY + ")Z")).findFirst().orElse(null);
                if (known == null || !(p.flow(bakery, find).definition(known, 0) instanceof FieldInsnNode models)) return null;
                // A helper only notes that a sprite is missing. Older bakeries note nothing.
                Symbol field = new Symbol(bakery, "", ""), sprite = null;
                List<Symbol> given = List.of();
                var arguments = List.of(Type.getArgumentTypes(method.desc));
                for (var argument : arguments) {
                    if (argument.getInternalName().equals("java/util/function/BiFunction")) sprite = new Symbol(argument.getInternalName(), "apply", "(" + ANY.repeat(2) + ")" + ANY);
                    else if (p.game(argument.getInternalName())) for (var look : p.code(argument.getInternalName()).methods)
                        if (look.desc.endsWith(material + ")" + model.sprite())) sprite = new Symbol(argument.getInternalName(), look.name, look.desc);
                    if (sprite == null) continue;
                    for (var call : p.facts().calls(bakery, method.name, method.desc))
                        if (p.flow(call).definition(call.at(), arguments.indexOf(argument) + 1) instanceof InvokeDynamicInsnNode function && function.bsmArgs.length > 1
                            && function.bsmArgs[1] instanceof Handle body && p.game(body.getOwner())) given = List.of(new Symbol(body.getOwner(), body.getName(), body.getDesc()), new Symbol(call.owner(), call.method().name, call.method().desc));
                    if (given.isEmpty()) return null;
                    break;
                }
                for (var own : p.code(bakery).fields) if (sprite == null && own.desc.startsWith("L") && p.game(Type.getType(own.desc).getInternalName()))
                    for (var look : p.code(Type.getType(own.desc).getInternalName()).methods) if (look.desc.equals("(" + material + ")" + model.sprite())) {
                        field = new Symbol(bakery, own.name, own.desc);
                        sprite = new Symbol(Type.getType(own.desc).getInternalName(), look.name, look.desc);
                    }
                if (sprite == null) return null;
                String all = unique(p.facts().implementors(root), type -> p.declares(type, sets(p, type), "()Ljava/util/Set;"), "parts");
                var questions = p.code(model.state()).methods.stream().filter(m -> (m.access & ACC_STATIC) == 0 && m.desc.startsWith("()")).toList();
                var turn = unique(questions, m -> m.desc.matches("\\(\\)L(?!java/)[^;]+;"), "turn");
                var locked = unique(questions, m -> m.desc.equals("()Z"), "lock");
                var found = new ArrayList<>(List.of(Symbol.of(models), field, new Symbol(model.face.owner(), "", ""), p.only(many.owner(), "()Ljava/util/List;"), new Symbol(all, sets(p, all), "()Ljava/util/Set;"),
                    Symbol.of(location), new Symbol(model.state(), turn.name, turn.desc), new Symbol(model.state(), locked.name, locked.desc), model.elements, model.sides, model.texture,
                    model.material, sprite));
                found.addAll(given);
                return found;
            }
        }
        return null;
    }

    private static String sets(Program p, String type) {
        return p.code(type).methods.stream().filter(m -> m.desc.equals("()Ljava/util/Set;")).map(m -> m.name).findFirst().orElse("");
    }

    /** Points: where the lookup of a sprite notes that a model misses it. */
    static final Pass MISSES = Edges.movable("model_misses", ONE, p -> {
        var sprites = ahead(p).stream().map(Model::sprite).toList();
        return p.facts().calls("com/google/common/collect/Multimap", "put", "(" + ANY.repeat(2) + ")Z").stream()
            .filter(call -> sprites.stream().anyMatch(sprite -> call.method().desc.endsWith(")" + sprite))).map(call -> new Pass.Site(call.owner(), List.of(call), List.of())).toList();
    }, (site, e) -> e.wrap(site.points().get(0), "Quads", "missing"));
}
