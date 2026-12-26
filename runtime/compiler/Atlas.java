package axial;

import java.util.*;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/**
 * A client that draws its atlas gives every still sprite its own texture, one copy and one barrier for each mip level.
 * One finished image per level needs none of them. Animated sprites keep their frames and their draws.
 */
final class Atlas {
    /** The uniform block of a sprite blit. */
    private static final String BLOCK = "SpriteAnimationInfo";

    /** Points: the entry of the first upload. Symbols: the draw of the animated sprites that ends it. */
    static final Pass UPLOAD = new Edges("atlas_upload", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String type : p.facts().literal(BLOCK)) for (var method : p.code(type).methods)
            if (method.desc.equals("()V") && (method.access & ACC_STATIC) == 0 && Facts.mentions(method, BLOCK)) sites.add(site(p, type, method));
        return sites;
    }, (site, e) -> {
        e.link(site.template());
        var stock = new LabelNode();
        e.enter(site.points().get(0), new VarInsnNode(ALOAD, 0), new MethodInsnNode(INVOKESPECIAL, site.owner(), "axial$compose", "()Z", false),
            new JumpInsnNode(IFEQ, stock), new VarInsnNode(ALOAD, 0), e.call(site.symbols().get(0)), new InsnNode(RETURN), stock);
    });

    /**
     * A region that is full asks all of its parts for room again for every further sprite. One that had no room for a
     * size never gets any, for that size or a larger one. Points: the question to a part. Symbols: how a sprite tells its size.
     */
    static final Pass SLOTS = new Edges("atlas_slots", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String owner : p.facts().users("java/lang/Math", "max")) for (var method : p.code(owner).methods) {
            if ((method.access & ACC_STATIC) != 0 || !method.desc.matches("\\(L[^;]+;\\)Z")) continue;
            var code = Flow.code(method);
            var again = code.stream().filter(node -> Facts.is(node, owner, method.name, method.desc)).toList();
            var size = new LinkedHashSet<Symbol>();
            for (int i = 1; i < code.size(); i++) if (code.get(i - 1) instanceof VarInsnNode load && load.var == 1 && number(code.get(i)) != null) size.add(number(code.get(i)));
            if (again.size() == 1 && size.size() == 2 && code.stream().filter(node -> Facts.is(node, "java/lang/Math", "max", "(II)I")).count() == 2)
                sites.add(new Pass.Site(owner, List.of(new Program.Point(owner, method, again.get(0))), List.copyOf(size)));
        }
        return sites;
    }, (site, e) -> {
        var question = site.points().get(0);
        String own = "axial$add";
        e.replace(question, new MethodInsnNode(INVOKESPECIAL, site.owner(), own, question.method().desc, false));
        var sizes = List.of(e.field("axial$width", "I"), e.field("axial$height", "I"));
        var ask = new LabelNode();
        var full = new LabelNode();
        var body = new MethodNode(ACC_PRIVATE | ACC_SYNTHETIC, own, question.method().desc, null, null);
        for (int i = 0; i < 2; i++) {
            body.instructions.add(new VarInsnNode(ALOAD, 1));
            body.instructions.add(read(e, site.symbols().get(i)));
            body.instructions.add(new VarInsnNode(ISTORE, 2 + i));
        }
        // No sprite is empty, so nothing had no room yet while both are zero.
        for (var node : List.of(new VarInsnNode(ALOAD, 0), e.get(sizes.get(0)), new JumpInsnNode(IFEQ, ask))) body.instructions.add(node);
        for (int i = 0; i < 2; i++)
            for (var node : List.of(new VarInsnNode(ILOAD, 2 + i), new VarInsnNode(ALOAD, 0), e.get(sizes.get(i)), new JumpInsnNode(IF_ICMPLT, ask))) body.instructions.add(node);
        for (var node : List.of(new InsnNode(ICONST_0), new InsnNode(IRETURN), ask, new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, 1),
            new MethodInsnNode(INVOKEVIRTUAL, site.owner(), question.method().name, question.method().desc, false), new JumpInsnNode(IFEQ, full),
            new InsnNode(ICONST_1), new InsnNode(IRETURN), full)) body.instructions.add(node);
        for (int i = 0; i < 2; i++)
            for (var node : List.of(new VarInsnNode(ALOAD, 0), new VarInsnNode(ILOAD, 2 + i), e.put(sizes.get(i)))) body.instructions.add(node);
        body.instructions.add(new InsnNode(ICONST_0));
        body.instructions.add(new InsnNode(IRETURN));
        body.maxLocals = 4;
        body.maxStack = 2;
        e.type.methods.add(body);
    });

    private static Symbol number(AbstractInsnNode node) {
        return node instanceof FieldInsnNode field && field.desc.equals("I") ? Symbol.of(field)
            : node instanceof MethodInsnNode call && call.desc.equals("()I") ? Symbol.of(call) : null;
    }

    private static AbstractInsnNode read(Edit e, Symbol number) { return number.descriptor().equals("I") ? e.get(number) : e.call(number); }

    private static Pass.Site site(Program p, String owner, MethodNode method) {
        var flow = p.flow(owner, method);
        var describe = call(method, "\\(Ljava/nio/ByteBuffer;IIIII\\)V");
        String sprite = describe.owner;
        var upload = call(method, "\\(L[^;]+;I\\)V");
        String texture = Type.getArgumentTypes(upload.desc)[0].getDescriptor();
        var create = call(method, "\\(Ljava/util/function/Supplier;IL[^;]+;IIII\\)" + texture);
        var width = (MethodInsnNode) flow.definition(create, 4);
        var contents = (MethodInsnNode) flow.definition(width, 0);
        var still = unique(method.instructions, node -> Facts.is(node, "java/util/List", "stream", "()Ljava/util/stream/Stream;"), "sprites");
        var views = (FieldInsnNode) unique(fields(method, owner), field -> field.desc.startsWith("[L"), "views");
        var redraw = unique(method.instructions, node -> node instanceof MethodInsnNode call && call.owner.equals(owner) && call.desc.equals("()V"), "animation");

        var write = p.method(p.only(width.owner, upload.desc));
        var levels = (FieldInsnNode) unique(write.instructions, node -> node.getOpcode() == GETFIELD && ((FieldInsnNode) node).desc.startsWith("[L"), "levels");
        // A mod can have code of its own in the upload of a sprite.
        if (!p.same(owner, method.name + method.desc) || !p.same(width.owner, write.name + write.desc)) throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, owner);
        String image = levels.desc.substring(2, levels.desc.length() - 1), view = views.desc.substring(2, views.desc.length() - 1);
        var whole = constructor(p, width.owner, "\\((L[^;]+;){2}L" + image + ";\\)V");
        var named = Type.getArgumentTypes(whole.descriptor());
        var typed = constructor(p, image, "\\(L[^;]+;IIZ\\)V");
        var format = Type.getArgumentTypes(typed.descriptor())[0];
        var template = new Template(p, owner, "Upload").type("Name", named[0].getInternalName()).type("Frame", named[1].getInternalName())
            .type("Texture", Type.getType(texture).getInternalName()).type("Format", format.getInternalName()).type("View", view)
            .type("Bitmap", image).type("Contents", width.owner).type("Sprite", sprite).type("Memory", "org/lwjgl/system/MemoryUtil")
            .member("name", field(p, owner, named[0].getDescriptor())).member("sprites", Symbol.of(flow.definition(still, 0)))
            .member("views", Symbol.of(views)).member("width", Symbol.of(flow.definition(describe, 4))).member("height", Symbol.of(flow.definition(describe, 5)))
            .member("View.texture", p.only(view, "()" + texture)).member("Frame.<init>", constructor(p, named[1].getInternalName(), "\\(II\\)V"))
            .member("Bitmap.<init>", constructor(p, image, "\\(IIZ\\)V")).member("Bitmap.close", new Symbol(image, "close", "()V"))
            .member("Bitmap.width", extent(p, image, typed, 2)).member("Bitmap.height", extent(p, image, typed, 3))
            .member("Bitmap.address", p.only(image, "()J")).member("Bitmap.format", p.only(image, "()" + format.getDescriptor()))
            .member("Contents.<init>", whole).member("Contents.width", Symbol.of(width)).member("Contents.height", Symbol.of(flow.definition(create, 5)))
            .member("Contents.upload", new Symbol(width.owner, write.name, write.desc)).member("Contents.levels", Symbol.of(levels))
            .member("Sprite.animated", p.only(sprite, "()Z")).member("Sprite.contents", Symbol.of(contents)).member("Sprite.describe", Symbol.of(describe));
        return new Pass.Site(owner, List.of(new Program.Point(owner, method, Flow.entry(method))), List.of(Symbol.of(redraw)), template);
    }

    private static MethodInsnNode call(MethodNode method, String desc) {
        return (MethodInsnNode) unique(method.instructions, node -> node instanceof MethodInsnNode call && call.desc.matches(desc), desc);
    }

    /** The distinct fields of one owner that a method reads. */
    private static Collection<FieldInsnNode> fields(MethodNode method, String owner) {
        var found = new LinkedHashMap<String, FieldInsnNode>();
        for (var node : method.instructions) if (node.getOpcode() == GETFIELD && ((FieldInsnNode) node).owner.equals(owner))
            found.putIfAbsent(((FieldInsnNode) node).name, (FieldInsnNode) node);
        return found.values();
    }

    private static Symbol field(Program p, String owner, String desc) {
        var field = unique(p.code(owner).fields, f -> (f.access & ACC_STATIC) == 0 && f.desc.equals(desc), owner + desc);
        return new Symbol(owner, field.name, field.desc);
    }

    private static Symbol constructor(Program p, String owner, String desc) {
        var method = unique(p.methods(owner), m -> m.name.equals("<init>") && m.desc.matches(desc), owner + desc);
        return new Symbol(owner, method.name, method.desc);
    }

    /** The getter of the field that a constructor fills from one of its parameters. */
    private static Symbol extent(Program p, String owner, Symbol constructor, int parameter) {
        var write = (FieldInsnNode) unique(p.method(constructor).instructions, node -> node.getOpcode() == PUTFIELD
            && node.getPrevious() instanceof VarInsnNode load && load.var == parameter, "extent");
        var getter = unique(p.methods(owner), m -> m.desc.equals("()I") && m.instructions.size() > 0
            && Flow.entry(m) instanceof VarInsnNode self && self.getNext() instanceof FieldInsnNode read
            && read.name.equals(write.name) && read.getNext().getOpcode() == IRETURN, "extent");
        return new Symbol(owner, getter.name, getter.desc);
    }
}
