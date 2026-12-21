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
        String image = levels.desc.substring(2, levels.desc.length() - 1), view = views.desc.substring(2, views.desc.length() - 1);
        var whole = constructor(p, width.owner, "\\((L[^;]+;){2}L" + image + ";\\)V");
        var named = Type.getArgumentTypes(whole.descriptor());
        var typed = constructor(p, image, "\\(L[^;]+;IIZ\\)V");
        var format = Type.getArgumentTypes(typed.descriptor())[0];
        var template = new Template(p, owner, "Upload").type("Name", named[0].getInternalName()).type("Frame", named[1].getInternalName())
            .type("Texture", Type.getType(texture).getInternalName()).type("Format", format.getInternalName()).type("View", view)
            .type("Bitmap", image).type("Contents", width.owner).type("Sprite", sprite).type("Memory", "org/lwjgl/system/MemoryUtil")
            .member("name", field(p, owner, named[0].getDescriptor())).member("sprites", symbol(flow.definition(still, 0)))
            .member("views", symbol(views)).member("width", symbol(flow.definition(describe, 4))).member("height", symbol(flow.definition(describe, 5)))
            .member("View.texture", p.only(view, "()" + texture)).member("Frame.<init>", constructor(p, named[1].getInternalName(), "\\(II\\)V"))
            .member("Bitmap.<init>", constructor(p, image, "\\(IIZ\\)V")).member("Bitmap.close", new Names.Symbol(image, "close", "()V"))
            .member("Bitmap.width", extent(p, image, typed, 2)).member("Bitmap.height", extent(p, image, typed, 3))
            .member("Bitmap.address", p.only(image, "()J")).member("Bitmap.format", p.only(image, "()" + format.getDescriptor()))
            .member("Contents.<init>", whole).member("Contents.width", symbol(width)).member("Contents.height", symbol(flow.definition(create, 5)))
            .member("Contents.upload", new Names.Symbol(width.owner, write.name, write.desc)).member("Contents.levels", symbol(levels))
            .member("Sprite.animated", p.only(sprite, "()Z")).member("Sprite.contents", symbol(contents)).member("Sprite.describe", symbol(describe));
        return new Pass.Site(owner, List.of(new Program.Point(owner, method, Flow.entry(method))), List.of(symbol(redraw)), template);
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

    private static Names.Symbol symbol(AbstractInsnNode node) {
        return node instanceof MethodInsnNode call ? new Names.Symbol(call.owner, call.name, call.desc)
            : new Names.Symbol(((FieldInsnNode) node).owner, ((FieldInsnNode) node).name, ((FieldInsnNode) node).desc);
    }

    private static Names.Symbol field(Program p, String owner, String desc) {
        var field = unique(p.code(owner).fields, f -> (f.access & ACC_STATIC) == 0 && f.desc.equals(desc), owner + desc);
        return new Names.Symbol(owner, field.name, field.desc);
    }

    private static Names.Symbol constructor(Program p, String owner, String desc) {
        var method = unique(p.code(owner).methods, m -> m.name.equals("<init>") && m.desc.matches(desc), owner + desc);
        return new Names.Symbol(owner, method.name, method.desc);
    }

    /** The getter of the field that a constructor fills from one of its parameters. */
    private static Names.Symbol extent(Program p, String owner, Names.Symbol constructor, int parameter) {
        var write = (FieldInsnNode) unique(p.method(constructor).instructions, node -> node.getOpcode() == PUTFIELD
            && node.getPrevious() instanceof VarInsnNode load && load.var == parameter, "extent");
        var getter = unique(p.code(owner).methods, m -> m.desc.equals("()I") && m.instructions.size() > 0
            && Flow.entry(m) instanceof VarInsnNode self && self.getNext() instanceof FieldInsnNode read
            && read.name.equals(write.name) && read.getNext().getOpcode() == IRETURN, "extent");
        return new Names.Symbol(owner, getter.name, getter.desc);
    }
}
