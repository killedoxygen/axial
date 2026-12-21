package axial;

import java.util.*;
import java.util.function.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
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
    private static final String MEMORY = "org/lwjgl/system/MemoryUtil";
    private static final String DEVICE = "org/lwjgl/openal/ALC10", OPEN = "alcOpenDevice";
    private static final String UNNAMED = "(Ljava/nio/ByteBuffer;)J", NAMED = "(Ljava/lang/CharSequence;)J";
    private static final int DEFAULT_NAME = 0x1012;

    static final Pass LAZY_DFU = movable("lazy_dfu", ONE, Edges::fixers,
        (site, e) -> e.wrap(site.points().get(0), "Fixers", "build"));

    static final Pass ARCHIVE_INDEX = movable("archive_index", EACH, Edges::archives,
        (site, e) -> site.points().forEach(point -> e.redirect(point, "PackArchive")));

    /** A launcher keeps the listing for the next start. The helper needs the class whose archive it may index. */
    static final Pass PACK_LISTING = movable("preparation_cache", ONE, Edges::listings, (site, e) -> e.replace(site.points().get(0),
        new LdcInsnNode(Type.getObjectType(site.owner())),
        Edit.helper("PackIndex", "find", LIST.replace(")", "Ljava/lang/Class;)"))));

    static final Pass TEXTURE_IO = movable("texture_io", EACH, Edges::images,
        (site, e) -> site.points().forEach(point -> e.redirect(point, "Images")));

    /** Files that the game finds beside its own classes, by a name that it puts together. */
    static final Pass ASSET_LOOKUP = movable("asset_lookup", EACH, Edges::assets,
        (site, e) -> site.points().forEach(point -> {
            var call = (MethodInsnNode) point.at();
            e.replace(point, Edit.helper("Assets", call.name, call.desc.replace("(", "(L" + call.owner + ";")));
        }));

    /** Symbols: the immutable shader source and the allocator that owns every returned buffer. */
    static final Pass SHADER_STAGES = movable("shader_stages", ONE, Edges::stages, (site, e) -> e.wrap(site.points().get(0), "Shaders", "compile",
        Type.getObjectType(site.symbols().get(0).owner()), Edit.handle(e.call(site.symbols().get(1)))));

    static final Pass CUTOUT_COVERAGE = new Edges("cutout_coverage", ONE, Edges::coverage, (site, e) -> e.link(site.template()));

    static final Pass MIPMAP_GAMMA = movable("mipmap_gamma", ONE, Edges::channels,
        (site, e) -> site.points().forEach(point -> e.redirect(point, "Gamma")));

    /** Preparation follows the point that settles which device the first request selects. */
    static final Pass AUDIO_INIT = movable("audio_init", EACH, Edges::devices, (site, e) -> {
        for (var point : site.points()) {
            var call = (MethodInsnNode) point.at();
            var open = new LdcInsnNode(new Handle(H_INVOKESTATIC, DEVICE, OPEN, call.owner.equals(DEVICE) ? NAMED : UNNAMED, false));
            var close = new LdcInsnNode(new Handle(H_INVOKESTATIC, DEVICE, "alcCloseDevice", "(J)Z", false));
            if (call.name.equals(OPEN)) e.wrap(point, "Audio", "open");
            else if (call.owner.equals(DEVICE)) e.after(point, new InsnNode(DUP), open, close,
                Edit.helper("Audio", "prepare", "(Ljava/lang/String;" + Edit.HANDLE + Edit.HANDLE + ")V"));
            else e.after(point, open, close, Edit.helper("Audio", "prepare", "(" + Edit.HANDLE + Edit.HANDLE + ")V"));
        }
    });

    /** A window on macOS has no icon of its own. Libraries that report this as an error would end the game. */
    static final Pass WINDOW_ICON = movable("window_icon", EACH,
        p -> grouped(p.facts().calls("org/lwjgl/glfw/GLFW", "glfwSetWindowIcon", "(JLorg/lwjgl/glfw/GLFWImage$Buffer;)V")),
        (site, e) -> site.points().forEach(point -> e.wrap(point, "Window", "icon")));

    /** An edit that depends on nothing but the instructions at its points and their operands. */
    static Pass movable(String id, Cardinality expects, Function<Program, List<Site>> matcher, BiConsumer<Site, Edit> rewriter) {
        return new Edges(id, expects, matcher, (site, e) -> {
            rewriter.accept(site, e);
            e.movable(site.points());
        });
    }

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

    // Later clients decode their textures natively and rarely need ImageIO. The oldest packs read their own icon
    // in a class that already carries the edit of its archive or its lookups.
    private static List<Site> images(Program p) {
        if (!p.facts().users("org/lwjgl/stb/STBImage", "stbi_load_from_memory").isEmpty()) return List.of();
        var packs = new HashSet<>(p.facts().users(ZIP, "<init>"));
        assets(p).forEach(site -> packs.add(site.owner()));
        return grouped(p.facts().calls(IMAGE, "read", READ).stream().filter(call -> !packs.contains(call.owner())).toList());
    }

    // Only the loader of Java 8 needs help. Some clients also check the path that it returns. The oldest ones keep
    // their files in other places.
    private static List<Site> assets(Program p) {
        if (Stream.of("/assets/", "assets").allMatch(name -> p.facts().literal(name).isEmpty())) return List.of();
        var lookups = Stream.concat(p.facts().calls("java/lang/Class", "getResource", "(Ljava/lang/String;)Ljava/net/URL;").stream(),
            p.facts().calls("java/lang/Class", "getResourceAsStream", "(Ljava/lang/String;)Ljava/io/InputStream;").stream())
            .filter(call -> !(p.flow(call).definition(call.at(), 1) instanceof LdcInsnNode));
        var checks = p.facts().calls("java/io/File", "getCanonicalPath", "()Ljava/lang/String;").stream()
            .filter(call -> (call.method().access & ACC_STATIC) != 0 && call.method().desc.equals("(Ljava/io/File;Ljava/lang/String;)Z"));
        return grouped(Stream.concat(lookups, checks).filter(call -> p.code(call.owner()).version < V9).toList());
    }

    // The compiler returns a buffer that its caller frees. A record of texts answers every request the same way.
    private static List<Site> stages(Program p) {
        var sites = new ArrayList<Site>();
        for (String compiler : p.facts().users("org/lwjgl/util/shaderc/Shaderc", "shaderc_compile_into_spv"))
            for (var method : p.code(compiler).methods) {
                if (!method.desc.matches("\\((Ljava/lang/String;){2}(L[^;]+;){4}\\)Ljava/nio/ByteBuffer;")) continue;
                String source = Type.getArgumentTypes(method.desc)[4].getInternalName();
                var read = p.code(source).methods.get(0);
                var allocate = Facts.unique(method.instructions, node -> node instanceof MethodInsnNode call && call.owner.equals(MEMORY)
                    && call.desc.equals("(I)Ljava/nio/ByteBuffer;"), "allocation");
                for (var call : p.facts().calls(compiler, method.name, method.desc)) for (String texts : p.facts().implementors(source))
                    if (p.type(texts).parent().equals("java/lang/Record") && p.declares(texts, read.name, read.desc))
                        sites.add(new Site(call.owner(), List.of(call), List.of(new Names.Symbol(texts, read.name, read.desc), symbol(allocate))));
            }
        return sites;
    }

    private static Names.Symbol symbol(AbstractInsnNode node) {
        var call = (MethodInsnNode) node;
        return new Names.Symbol(call.owner, call.name, call.desc);
    }

    // The share of samples above a cutoff, on a fixed grid between each four neighbouring texels.
    private static List<Site> coverage(Program p) {
        var sites = new ArrayList<Site>();
        for (String owner : p.facts().users("java/lang/Math", "clamp")) for (var method : p.code(owner).methods) {
            if ((method.access & ACC_STATIC) == 0 || !method.desc.matches("\\(L[^;]+;FF\\)F")) continue;
            String image = Type.getArgumentTypes(method.desc)[0].getInternalName();
            var constants = new HashSet<Object>();
            var reads = new ArrayList<MethodInsnNode>();
            for (var node : method.instructions) {
                if (node instanceof LdcInsnNode constant) constants.add(constant.cst);
                if (node instanceof MethodInsnNode call && call.owner.equals(image) && call.desc.equals("(II)I")) reads.add(call);
            }
            if (reads.size() != 4 || !constants.equals(Set.of(.5f, 4f, 16f))) continue;
            var flow = p.flow(owner, method);
            sites.add(new Site(owner, List.of(), List.of(), new Template(p, owner, "Cutout").type("Image", image)
                .member("coverage", new Names.Symbol(owner, method.name, method.desc)).member("Image.getPixel", symbol(reads.get(0)))
                .member("Image.getWidth", extent(flow, method, reads.get(0), 1)).member("Image.getHeight", extent(flow, method, reads.get(0), 2))));
        }
        return sites;
    }

    /** The size that bounds a coordinate, less the one neighbour that each step also reads. */
    private static Names.Symbol extent(Flow flow, MethodNode method, MethodInsnNode read, int coordinate) {
        var bound = Facts.unique(method.instructions, node -> node.getOpcode() == IF_ICMPGE
            && flow.source(node, 0).equals(flow.source(read, coordinate)), "extent");
        var last = flow.definition(bound, 1);
        if (last == null || last.getOpcode() != ISUB || flow.definition(last, 1).getOpcode() != ICONST_1
                || !(flow.definition(last, 0) instanceof MethodInsnNode size)) throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, "extent");
        return symbol(size);
    }

    private static List<Site> channels(Program p) {
        var gamma = p.facts().calls("java/lang/Math", "pow", "(DD)D").stream().filter(call ->
            p.flow(call).definition(call.at(), 1) instanceof LdcInsnNode power && power.cst.equals(2.2d)).toList();
        // Each blend converts four samples of one channel. Any other shape is a different calculation.
        var uploads = p.facts().users(GL, "glTexImage2D");
        return grouped(gamma).stream().filter(site -> uploads.contains(site.owner())).filter(site -> {
            var methods = new HashMap<MethodNode, Integer>();
            for (var point : site.points()) methods.merge(point.method(), 1, Integer::sum);
            return methods.size() == 2 && methods.values().stream().allMatch(count -> count == 4);
        }).toList();
    }

    /** One site per class. */
    private static List<Site> grouped(List<Program.Point> points) {
        var owners = new LinkedHashMap<String, List<Program.Point>>();
        for (var point : points) owners.computeIfAbsent(point.owner(), n -> new ArrayList<>()).add(point);
        return owners.entrySet().stream().map(entry -> new Site(entry.getKey(), entry.getValue(), List.of())).toList();
    }

    // A request without a name always selects the same device. Later clients look up the name of the default
    // device and ask for that one first, unless a setting names another.
    private static List<Site> devices(Program p) {
        var requests = p.facts().calls(DEVICE, OPEN, NAMED);
        if (requests.isEmpty()) return single(p.facts().calls(DEVICE, OPEN, UNNAMED).stream().flatMap(open -> unnamed(p, open).stream()).toList());
        var names = p.facts().calls(DEVICE, "alcGetString", "(JI)Ljava/lang/String;").stream().filter(call -> {
            var flow = p.flow(call);
            return pushes(flow.definition(call.at(), 0), LCONST_0) && flow.definition(call.at(), 1) instanceof IntInsnNode query && query.operand == DEFAULT_NAME;
        }).toList();
        return single(names).isEmpty() ? List.of() : grouped(Stream.of(names.get(0), single(requests).get(0)).toList());
    }

    private static <T> List<T> single(List<T> found) {
        if (found.size() > 1) throw new Contracts.Refused(Contracts.Reason.AMBIGUOUS, DEVICE);
        return found;
    }

    // The library object must own its whole construction so that preparation starts exactly once per object.
    private static List<Site> unnamed(Program p, Program.Point open) {
        var type = p.code(open.owner());
        var created = new ArrayList<Program.Point>();
        for (var method : type.methods) for (var node : method.instructions)
            if (method.name.equals("<init>") && Facts.is(node, "java/lang/Object", "<init>", "()V")
                    && p.flow(open.owner(), method).source(node, 0).isEmpty())
                created.add(new Program.Point(open.owner(), method, node));
        return type.superName.equals("java/lang/Object") && created.size() == 1 && pushes(p.flow(open).definition(open.at(), 0), ACONST_NULL)
            ? List.of(new Site(open.owner(), List.of(created.get(0), open), List.of())) : List.of();
    }

    private static boolean pushes(AbstractInsnNode node, int constant) { return node != null && node.getOpcode() == constant; }
}
