package axial;

import java.util.*;
import java.util.function.*;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Library calls anchor these edits. No game name or release number takes part in a match. */
record Edges(String id, Pass.Cardinality expects, Function<Program, List<Pass.Site>> matcher,
             BiConsumer<Pass.Site, Edit> rewriter) implements Pass {
    private static final String BUILDER = "com/mojang/datafixers/DataFixerBuilder";
    private static final String RULES = "(Ljava/util/concurrent/Executor;)Lcom/mojang/datafixers/DataFixer;";
    private static final String ZIP = "java/util/zip/ZipFile";
    private static final String FILES = "java/nio/file/Files";
    private static final String LIST = "(Ljava/nio/file/Path;ILjava/util/function/BiPredicate;[Ljava/nio/file/FileVisitOption;)Ljava/util/stream/Stream;";
    private static final String IMAGE = "javax/imageio/ImageIO", GL = "org/lwjgl/opengl/GL11";
    private static final String READ = "(Ljava/io/InputStream;)Ljava/awt/image/BufferedImage;";
    private static final String DEVICE = "org/lwjgl/openal/ALC10";

    static final Pass LAZY_DFU = new Edges("lazy_dfu", ONE, Edges::fixers,
        (site, e) -> e.wrap(site.points().get(0), "Fixers", "build"));

    static final Pass ARCHIVE_INDEX = new Edges("archive_index", EACH, Edges::archives,
        (site, e) -> site.points().forEach(point -> e.redirect(point, "PackArchive")));

    /** The helper needs the class whose archive it may index. */
    static final Pass PACK_PATHS = new Edges("pack_paths", ONE, Edges::listings, (site, e) -> e.replace(site.points().get(0),
        new LdcInsnNode(Type.getObjectType(site.owner())),
        Edit.helper("PackIndex", "find", LIST.replace(")", "Ljava/lang/Class;)"))));

    static final Pass TEXTURE_IO = new Edges("texture_io", ONE, Edges::images,
        (site, e) -> site.points().forEach(point -> e.redirect(point, "Images")));

    static final Pass MIPMAP_GAMMA = new Edges("mipmap_gamma", ONE, Edges::channels,
        (site, e) -> site.points().forEach(point -> e.redirect(point, "Gamma")));

    static final Pass AUDIO_INIT = new Edges("audio_init", ONE, Edges::devices, (site, e) -> {
        var open = site.points().get(1);
        e.after(site.points().get(0), new LdcInsnNode(Edit.handle((MethodInsnNode) open.at())),
            Edit.helper("Audio", "prepare", "(" + Edit.HANDLE + ")V"));
        e.wrap(open, "Audio", "open");
    });

    @Override public List<Site> match(Program p) { return matcher.apply(p); }
    @Override public void rewrite(Site site, Edit e) { rewriter.accept(site, e); }

    // Both entry points submit optional rewrites after the rule table is complete.
    // Builders that select types never wait for this work and stay unchanged.
    private static List<Site> fixers(Program p) {
        var sites = new ArrayList<Site>();
        for (String name : List.of("build", "buildOptimized"))
            for (var call : p.facts().calls(BUILDER, name, RULES)) sites.add(new Site(call.owner(), List.of(call), List.of()));
        return sites;
    }

    private static List<Site> archives(Program p) {
        var sites = new ArrayList<Site>();
        for (var open : p.facts().calls(ZIP, "<init>", "(Ljava/io/File;)V")) {
            var created = p.flow(open).definition(open.at(), 0);
            if (created == null || created.getOpcode() != NEW) continue;
            sites.add(new Site(open.owner(), List.of(new Program.Point(open.owner(), open.method(), created), open), List.of()));
        }
        return sites;
    }

    // Resource packs list their files through one method. It fills in names, a root and a path.
    private static List<Site> listings(Program p) {
        var owners = p.facts().declared("(Ljava/lang/String;Ljava/nio/file/Path;Ljava/util/List;L");
        return p.facts().calls(FILES, "find", LIST).stream().filter(call -> owners.contains(
            new Names.Symbol(call.owner(), call.method().name, call.method().desc))).map(call -> new Site(call.owner(), List.of(call), List.of())).toList();
    }

    // Clients that configure the image cache already avoid temporary files.
    private static List<Site> images(Program p) {
        if (!p.facts().users(IMAGE, "setUseCache").isEmpty()) return List.of();
        return grouped(p, p.facts().calls(IMAGE, "read", READ));
    }

    private static List<Site> channels(Program p) {
        var gamma = p.facts().calls("java/lang/Math", "pow", "(DD)D").stream().filter(call ->
            p.flow(call).definition(call.at(), 1) instanceof LdcInsnNode power && power.cst.equals(2.2d)).toList();
        // Each blend converts four samples of one channel. Any other shape is a different calculation.
        return grouped(p, gamma).stream().filter(site -> {
            var methods = new HashMap<MethodNode, Integer>();
            for (var point : site.points()) methods.merge(point.method(), 1, Integer::sum);
            return methods.size() == 2 && methods.values().stream().allMatch(count -> count == 4);
        }).toList();
    }

    /** One site per class that also uploads textures. */
    private static List<Site> grouped(Program p, List<Program.Point> points) {
        var uploads = p.facts().users(GL, "glTexImage2D");
        var owners = new LinkedHashMap<String, List<Program.Point>>();
        for (var point : points)
            if (uploads.contains(point.owner())) owners.computeIfAbsent(point.owner(), n -> new ArrayList<>()).add(point);
        return owners.entrySet().stream().map(entry -> new Site(entry.getKey(), entry.getValue(), List.of())).toList();
    }

    // Only the null name always selects the same device. The library object must
    // own its whole construction so that preparation starts exactly once per object.
    private static List<Site> devices(Program p) {
        var sites = new ArrayList<Site>();
        for (var open : p.facts().calls(DEVICE, "alcOpenDevice", "(Ljava/nio/ByteBuffer;)J")) {
            var name = p.flow(open).definition(open.at(), 0);
            if (name == null || name.getOpcode() != ACONST_NULL) continue;
            var type = p.code(open.owner());
            var created = new ArrayList<Program.Point>();
            for (var method : type.methods) for (var node : method.instructions)
                if (method.name.equals("<init>") && Facts.is(node, "java/lang/Object", "<init>", "()V")
                        && p.flow(open.owner(), method).source(node, 0).isEmpty())
                    created.add(new Program.Point(open.owner(), method, node));
            if (type.superName.equals("java/lang/Object") && created.size() == 1)
                sites.add(new Site(open.owner(), List.of(created.get(0), open), List.of()));
        }
        return sites;
    }
}
