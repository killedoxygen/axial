package axial;

import axial.runtime.Packing;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.function.*;
import java.util.stream.Stream;
import java.util.zip.*;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static axial.Contracts.*;
import static axial.Families.Family;
import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Small generated archives exercise the production index, resolver, and refusal boundaries. */
public final class TestCompiler {
    private static final String MAIN = "net/minecraft/client/main/Main";
    private static final Symbol HELPER = new Symbol("a/Helper", "read", "()I");
    private static final Family ROOT = family("read", "a/Owner", List.of(HELPER), e -> {});
    private static final Family NEXT = new Family("next", List.of("read"), List.of(new Edges("next", EACH, p -> List.of(
        new Pass.Site("a/Next", List.of(), List.of())), (site, e) -> {})));
    private static final Family OTHER = family("other", MAIN, List.of(), e -> {});
    private static final List<Family> RULES = List.of(NEXT, ROOT, OTHER);

    /** Match the methods that answer with a counter. */
    private static Family family(String id, String owner, List<Symbol> symbols, Consumer<Edit> edit) {
        return new Family(id, List.of(), List.of(new Edges(id, ONE, p -> {
            var sites = new ArrayList<Pass.Site>();
            for (var method : p.code(owner).methods) for (var node : method.instructions)
                if (node.getOpcode() == IRETURN && p.flow(owner, method).definition(node, 0) instanceof FieldInsnNode)
                    sites.add(new Pass.Site(owner, List.of(new Program.Point(owner, method, node)), symbols));
            return sites;
        }, (site, e) -> edit.accept(e))));
    }

    private final Path folder;
    private int checks;

    private TestCompiler(Path folder) { this.folder = folder; }

    private static byte[] type(String name, String change) {
        var writer = new ClassWriter(0);
        writer.visit(V21, ACC_PUBLIC, name, null, "java/lang/Object", null);
        writer.visitField(ACC_PRIVATE, "count", "I", null, null).visitEnd();
        for (String signature : change.equals("ambiguous") ? List.of("()I", "(I)I") : List.of("()I")) {
            var method = writer.visitMethod(ACC_PUBLIC, "read", signature, null, null);
            method.visitCode();
            if (change.equals("behavior")) method.visitInsn(ICONST_0);
            else {
                method.visitVarInsn(ALOAD, 0);
                method.visitFieldInsn(GETFIELD, name, "count", "I");
            }
            method.visitInsn(IRETURN);
            method.visitMaxs(1, 3);
            method.visitEnd();
        }
        writer.visitEnd();
        return writer.toByteArray();
    }

    private Inputs.FileSpec jar(String change, String... classes) throws IOException {
        return jarAt(V21, change, classes);
    }

    private Inputs.FileSpec jarAt(int major, String change, String... classes) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (String name : classes) {
                zip.putNextEntry(new ZipEntry(name + ".class"));
                byte[] data = type(name, name.equals("a/Owner") ? change : "");
                data[7] = (byte) major;
                zip.write(data);
                zip.closeEntry();
            }
        }
        return file(bytes.toByteArray());
    }

    private Inputs.FileSpec file(byte[] data) throws IOException {
        String digest = Inputs.digest(data);
        Files.write(folder.resolve(digest), data);
        return new Inputs.FileSpec(digest, digest);
    }

    private Inputs index(int java, Inputs.FileSpec base, List<Inputs.FileSpec> libs) throws IOException {
        return new Inputs(folder, new Inputs.Request(java, base, libs));
    }

    private void check(boolean ok) {
        if (!ok) throw new AssertionError("check " + checks);
        checks++;
    }

    private void refused(Inputs inputs, Reason reason) {
        var plans = Compiler.resolve(inputs, RULES).plans();
        check(plans.get("read").refusalReason().code() == reason);
        check(plans.get("other").refusalReason() == null);
        check(plans.get("next").refusalReason().code() == Reason.MISSING_PREREQUISITE);
    }

    private interface Action { void run() throws Exception; }
    private void invalid(String code, Action action) throws Exception {
        try {
            action.run();
            throw new AssertionError("accepted " + code);
        } catch (IOException | IllegalArgumentException error) {
            check(code.equals(error.getMessage()));
        }
    }

    private void test() throws Exception {
        TestDelivery.verify(folder);
        TestPasses.verify(folder);
        TestStartup.verify(folder);
        TestLambdas.verify(folder);
        TestHooks.verify();
        TestLoading.verify(folder);
        visibility();
        var base = jar("", MAIN, "a/Owner", "a/Next");
        var helper = List.of(jar("", "a/Helper"));
        var inputs = index(21, base, helper);
        var plans = Compiler.resolve(inputs, RULES).plans();
        check(plans.values().stream().allMatch(p -> p.refusalReason() == null));
        refused(index(21, base, List.of()), Reason.MISSING_CLASS);
        var changed = jar("behavior", "a/Owner");
        refused(index(21, base, List.of(changed)), Reason.AMBIGUOUS_CLASS);
        for (var entry : Map.of("ambiguous", Reason.AMBIGUOUS, "behavior", Reason.MISSING).entrySet())
            refused(index(21, jar(entry.getKey(), MAIN, "a/Owner", "a/Next"), helper), entry.getValue());
        var linked = Compiler.run(inputs, RULES);
        check(linked.emitted().keySet().equals(Set.of("a/Owner", "a/Next", MAIN)));
        // An edit that fails verification refuses itself and its dependents only.
        for (var bad : List.of(new InsnNode(FCONST_0), new FieldInsnNode(GETSTATIC, "a/Absent", "value", "La/Absent;"),
                Edit.helper("Startup", "begin", "(I)I"))) {
            var broken = family("read", "a/Owner", List.of(), e -> e.type.methods.get(0).instructions.insertBefore(
                e.type.methods.get(0).instructions.getLast(), bad));
            var result = Compiler.run(inputs, List.of(broken, NEXT, OTHER));
            check(result.classes().keySet().equals(Set.of(MAIN)));
            check(result.capabilities().get(0).refusalReason().code() == Reason.UNVERIFIED);
            check(result.capabilities().get(1).refusalReason().code() == Reason.MISSING_PREREQUISITE);
        }

        foreign();
        shaped();
        versions();

        var competing = family("second", "a/Owner", List.of(), e -> {});
        check(Compiler.resolve(inputs, List.of(ROOT, competing)).plans().get("second").refusalReason().code()
             == Reason.OUTPUT_CONFLICT);
        invalid("UNRESOLVED_GRAPH", () -> Compiler.resolve(inputs, List.of(NEXT)));
        invalid("DUPLICATE_CAPABILITY", () -> Compiler.resolve(inputs, List.of(ROOT, ROOT)));
        invalid("JAVA_TARGET", () -> index(17, base, helper));
        invalid("JAVA_TARGET", () -> index(26, base, helper));
        for (int target : List.of(8, 16, 17)) {
            int major = target + 44;
            var old = jarAt(major, "", MAIN, "a/Owner", "a/Next");
            var classic = index(target, old, List.of(jarAt(major, "", "a/Helper")));
            check(Compiler.resolve(classic, RULES).plans().get("read").refusalReason() == null);
            refused(index(target, old, helper), Reason.JAVA_TARGET);
            check(new ClassReader(Compiler.run(classic, RULES).classes().get("a/Owner")).readInt(4) == major);
            invalid("JAVA_TARGET", () -> index(target - 1, old, List.of()));
        }
        invalid("DIGEST_MISMATCH", () -> index(21, new Inputs.FileSpec(base.path(), "bad"), helper));
        invalid("INVALID_ARCHIVE", () -> index(21, file(new byte[64]), helper));
        byte[] zip = Files.readAllBytes(folder.resolve(base.path()));
        invalid("INVALID_ARCHIVE", () -> index(21, file(Arrays.copyOf(zip, zip.length-1)), helper));
        System.out.println("Compiler checks passed: " + checks);
    }

    /** One class of the game, which a mod changed. */
    private static byte[] owner(Consumer<ClassNode> mod) {
        var type = new ClassNode();
        type.visit(V17, ACC_PUBLIC, "a/Owner", null, "java/lang/Object", null);
        type.visitField(ACC_PRIVATE | ACC_STATIC, "value", "I", null, null);
        for (String name : List.of("target", "helper", "unrelated")) {
            var method = type.visitMethod(ACC_PRIVATE | ACC_STATIC, name, "()I", null, null);
            if (name.equals("target")) method.visitMethodInsn(INVOKESTATIC, "a/Owner", "helper", "()I", false);
            else if (name.equals("helper")) method.visitFieldInsn(GETSTATIC, "a/Owner", "value", "I");
            else method.visitInsn(ICONST_0);
            method.visitInsn(IRETURN);
        }
        mod.accept(type);
        var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
        type.accept(writer);
        return writer.toByteArray();
    }

    private static Consumer<ClassNode> inject(int method) { return type -> type.methods.get(method).instructions.insert(new InsnNode(NOP)); }

    private static List<Pass.Site> calls(Program p) {
        return p.facts().calls("a/Owner", "helper", "()I").stream().map(call -> new Pass.Site("a/Owner", List.of(call), List.of())).toList();
    }

    /** Which passes the class still takes. Methods: 0 has the edit, 1 is what that calls and 2 is any other. */
    private void taken(String passes, boolean told, Consumer<ClassNode> mod) {
        var original = new HashMap<String, byte[]>();
        original.put("a/Owner", told ? owner(type -> {}) : null);
        var inputs = new Inputs(17, Map.of("a/Owner", owner(mod)), original, name -> true);
        var before = Edges.movable("before", ONE, TestCompiler::calls, (site, e) -> e.before(site.points().get(0), Edit.helper("Startup", "settle", "()V")));
        var instead = new Edges("instead", ONE, TestCompiler::calls, (site, e) -> e.replace(site.points().get(0), new InsnNode(ICONST_1)));
        var reads = Edges.movable("reads", ONE, p -> p.code("a/Owner").methods.get(1).instructions.size() == 0 ? List.of() : List.of(new Pass.Site("a/Owner",
            List.of(new Program.Point("a/Owner", p.code("a/Owner").methods.get(1), Stream.of(p.code("a/Owner").methods.get(1).instructions.toArray())
                .filter(node -> node.getOpcode() == GETSTATIC).findFirst().orElseThrow())), List.of())), (site, e) -> e.replace(site.points().get(0), new InsnNode(ICONST_2)));
        var plan = Compiler.resolve(inputs, List.of(new Family("all", List.of(), List.of(before, instead, reads)))).plans().get("all");
        check(passes.equals(plan.adapter()));
        var branch = new Edges("branch", ONE, p -> List.of(new Pass.Site("a/Owner", List.of(new Program.Point("a/Owner", p.code("a/Owner").methods.get(0),
            Flow.entry(p.code("a/Owner").methods.get(0)))), List.of())), (site, e) -> {
                var rest = new LabelNode();
                e.enter(site.points().get(0), new InsnNode(ICONST_0), new JumpInsnNode(IFEQ, rest), new InsnNode(ICONST_0), new InsnNode(IRETURN), rest);
            });
        var skips = Compiler.resolve(inputs, List.of(new Family("branch", List.of(), List.of(branch)))).plans().get("branch").refusalReason();
        check(passes.contains("instead") ? skips == null : skips.code() == Reason.OWNERSHIP_CONFLICT);
    }

    /** A mod adds a member of the same shape, which nobody mistakes for the one of the game. */
    private void shaped() {
        var type = owner(node -> {
            node.methods.removeIf(m -> !m.name.equals("target"));
            node.visitMethod(ACC_PUBLIC, "added", "()I", null, null).visitInsn(ICONST_0);
            node.visitField(ACC_PUBLIC, "another", "I", null, null);
        });
        var original = owner(node -> node.methods.removeIf(m -> !m.name.equals("target")));
        for (boolean told : new boolean[]{true, false}) {
            var known = new HashMap<String, byte[]>();
            known.put("a/Owner", told ? original : null);
            var program = new Program(new Inputs(17, Map.of("a/Owner", type), known, name -> true));
            for (String desc : List.of("()I", "I")) {
                try {
                    check(program.only("a/Owner", desc).name().equals(desc.equals("I") ? "value" : "target") && told);
                } catch (Refused ambiguous) {
                    check(!told && ambiguous.reason.code() == Reason.AMBIGUOUS);
                }
            }
        }
    }

    private void foreign() {
        taken("before instead reads", true, type -> {});
        taken("before instead reads", true, inject(2));
        taken("before reads", true, inject(0));
        taken("before reads", true, inject(1));
        taken("before", false, type -> {});
        // Nobody keeps this field up to date any more, so no other class may see it.
        taken("before instead", true, type -> type.fields.get(0).access = ACC_PUBLIC | ACC_STATIC);
        taken("before instead", true, type -> {
            var added = type.visitMethod(ACC_PRIVATE | ACC_STATIC, "added", "()I", null, null);
            added.visitFieldInsn(GETSTATIC, "a/Owner", "value", "I");
            added.visitInsn(IRETURN);
        });
    }

    interface Model { Collection<Object> names(Function<Object, Model> find); }

    /** Versions of a mod for what a model answers. An edit asks once and leaves out the rest, which only the first ones can't tell. */
    abstract static class Versions implements Model {
        private static final Map<Object, Object> KNOWN = new HashMap<>();
        private static int total;
        private List<Model> parts;
        private Object[] row;
        private Collection<Object> kept;
        private int count;

        Collection<Object> steadyWalk(Function<Object, Model> find) {
            var names = new HashSet<Object>();
            for (Model part : parts) if (part != null && !names.contains(part)) names.addAll(part.names(find));
            for (int i = 0; i < parts.size(); i++) names.add(row[i]);
            return names;
        }
        Collection<Object> steadyFound(Function<Object, Model> find) { return find.apply(first()).names(find); }
        private Object first() { return parts.isEmpty() ? null : parts.get(0); }

        Collection<Object> keepsCounter(Function<Object, Model> find) { count++; return Set.of(); }
        Collection<Object> keepsTotal(Function<Object, Model> find) { total++; return Set.of(); }
        Collection<Object> keepsAnswer(Function<Object, Model> find) { return kept != null ? kept : (kept = new HashSet<>()); }
        Collection<Object> keepsTable(Function<Object, Model> find) { KNOWN.put(this, find); return Set.of(); }
        Collection<Object> keepsList(Function<Object, Model> find) { kept.add(this); return Set.of(); }
        Collection<Object> keepsCast(Function<Object, Model> find) { ((ArrayList<Object>) kept).add(this); return Set.of(); }
        Collection<Object> keepsEither(Function<Object, Model> find) { var names = find == null ? kept : new HashSet<>(); names.add(this); return names; }
        Collection<Object> keepsRow(Function<Object, Model> find) { row[0] = find; return Set.of(); }
        Collection<Object> keepsRest(Function<Object, Model> find) { var parts = this.parts.iterator(); parts.next(); parts.remove(); return Set.of(); }
        Collection<Object> keepsDeeper(Function<Object, Model> find) { note(); return Set.of(); }
        private void note() { count = 1; }
        Collection<Object> keepsUnseen(Function<Object, Model> find) { return open(); }
        abstract Collection<Object> open();
        Collection<Object> keepsPrint(Function<Object, Model> find) { System.out.println(this); return Set.of(); }
        Collection<Object> keepsAction(Function<Object, Model> find) { parts.forEach(part -> count++); return Set.of(); }
    }

    private void versions() throws IOException {
        var bytes = new HashMap<String, byte[]>();
        for (var type : List.of(Model.class, Versions.class)) try (var in = type.getResourceAsStream("/" + Type.getInternalName(type) + ".class")) { bytes.put(Type.getInternalName(type), in.readAllBytes()); }
        var program = new Program(new Inputs(17, bytes, Map.of(), name -> true));
        String owner = Type.getInternalName(Versions.class), desc = "(Ljava/util/function/Function;)Ljava/util/Collection;";
        for (var method : program.code(owner).methods) if (method.name.matches("(steady|keeps).*")) {
            boolean reads = Models.reads(program, new Symbol(owner, method.name, desc), List.of(new Symbol(owner, "names", desc)), new HashSet<>());
            if (reads != method.name.startsWith("steady")) throw new AssertionError(method.name);
            checks++;
        }
    }

    private byte[] nested(String name, String host, String member) {
        var writer = new ClassWriter(0);
        writer.visit(V21, 0, name, null, "java/lang/Object", null);
        if (host != null) writer.visitNestHost(host);
        if (member != null) writer.visitNestMember(member);
        writer.visitEnd();
        return writer.toByteArray();
    }

    private void visibility() throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var type : List.of(nested("shapes/Voxel", "shapes/Queries", null), nested("shapes/Queries", null, "shapes/Voxel"),
                    nested("shapes/Other", null, null), nested("level/Traversal", null, null))) {
                zip.putNextEntry(new ZipEntry(new ClassReader(type).getClassName() + ".class"));
                zip.write(type);
            }
        }
        var program = new Program(index(21, file(bytes.toByteArray()), List.of()));
        for (var from : Map.of("level/Traversal", 1, "shapes/Other", 3, "shapes/Queries", 4, "shapes/Voxel", 4).entrySet()) {
            int allowed = 0;
            for (int access : new int[]{ACC_PUBLIC, ACC_PROTECTED, 0, ACC_PRIVATE}) {
                try {
                    program.accessible(from.getKey(), "shapes/Voxel", access, "shape");
                    allowed++;
                } catch (Refused refusal) {
                    check(refusal.reason.code() == Reason.ACCESS);
                }
            }
            check(allowed == from.getValue());
        }
    }

    private static void packing() {
        for (int size : new int[]{16, 256}) {
            short[] index = size > 16 ? new short[2 * size] : null;
            var entries = new ArrayList<Object>();
            for (int i = 1; i <= size; i++)
                assert Packing.intern(entries, index, new String("equal")) == i;
            for (int i = size; i > 0; i--)
                assert Packing.intern(entries, index, entries.get(i - 1)) == i;
            assert entries.size() == size;
        }

        var random = new Random(91262);
        for (int size : new int[]{1, 63, 64, 65, 4096}) {
            for (int bits = 1; bits <= 8; bits++) {
                int lanes = 64 / bits;
                long[] input = new long[(size + lanes - 1) / lanes];
                int[] cells = new int[size];
                for (int i = 0; i < size; i++) {
                    cells[i] = random.nextInt(1 << bits);
                    input[i / lanes] |= (long) cells[i] << (bits * (i % lanes));
                }
                for (int width = 1; width <= 12; width++) {
                    short[] translation = new short[1 << bits];
                    int bound = 1 << width;
                    for (int i = 0; i < translation.length; i++)
                        translation[i] = (short) (random.nextInt(bound) + 1);
                    int perWord = 64 / width;
                    long[] expected = new long[(size + perWord - 1) / perWord];
                    for (int i = 0; i < size; i++)
                        expected[i / perWord] |= (long) (translation[cells[i]] - 1) << (width * (i % perWord));
                    assert Arrays.equals(expected, Packing.encode(input, size, bits, translation, width));
                }
            }
        }
    }

    public static void main(String[] args) throws Throwable {
        // Players choose where their games are.
        Path folder = Files.createDirectory(Path.of(args[0], "Größe Spiele #1 100%25+"));
        packing();
        axial.load.TestPlugins.verify(folder);
        axial.runtime.TestPreparation.verify();
        new TestCompiler(folder).test();
    }
}
