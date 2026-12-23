package axial;

import axial.runtime.Packing;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.function.Consumer;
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
    private static final Names.Symbol HELPER = new Names.Symbol("a/Helper", "read", "()I");
    private static final Family ROOT = family("read", "a/Owner", List.of(HELPER), e -> {});
    private static final Family NEXT = new Family("next", List.of("read"), List.of(new Edges("next", EACH, p -> List.of(
        new Pass.Site("a/Next", List.of(), List.of())), (site, e) -> {})));
    private static final Family OTHER = family("other", MAIN, List.of(), e -> {});
    private static final List<Family> RULES = List.of(NEXT, ROOT, OTHER);

    /** Match the methods that answer with a counter. */
    private static Family family(String id, String owner, List<Names.Symbol> symbols, Consumer<Edit> edit) {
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

    private Inputs index(int java, Inputs.FileSpec base, List<Inputs.FileSpec> patches,
                         List<Inputs.FileSpec> libs) throws IOException {
        return new Inputs(folder, new Inputs.Request(java, "named", base, patches, libs, null, null));
    }

    private void check(boolean ok) {
        if (!ok) throw new AssertionError("check " + checks);
        checks++;
    }

    private void refused(Inputs inputs, Map<String, String> changed, Reason reason) {
        var plans = Compiler.resolve(inputs, RULES, changed).plans();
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

    private Inputs.FileSpec mappingArchive(String member, String mapping) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            zip.putNextEntry(new ZipEntry(member));
            zip.write(mapping.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        return file(bytes.toByteArray());
    }

    private void mappings() throws Exception {
        String pg = "demo.Owner -> a:\n    demo.Item[] items -> f\n    1:3:demo.Item get(demo.Item[],int) -> g\n"
             + "demo.Item -> b:\n";
        String desc = "([Ldemo/Item;I)Ldemo/Item;";
        for (String text : List.of(
                "v1\tofficial\tintermediary\nCLASS\ta\tA\nCLASS\tb\tB\nFIELD\ta\t[Lb;\tf\tF\nMETHOD\ta\t([Lb;I)Lb;\tg\tG",
                "tiny\t2\t0\tofficial\tintermediary\nc\ta\tA\n\tf\t[Lb;\tf\tF\n\tm\t([Lb;I)Lb;\tg\tG\nc\tb\tB",
                "CL: a A\nCL: b B\nFD: a/f A/F\nMD: a/g ([Lb;I)Lb; A/G ([LB;I)LB;",
                "a A\n\tf F\n\tg ([Lb;I)Lb; G\nb B",
                "tsrg2 obf srg id\na A 1\n\tf F 2\n\tg ([Lb;I)Lb; G 3\nb B 4")) {
            var names = Names.read(text.contains("intermediary") ? "intermediary" : "srg", pg, text, Set.of());
            check(names.symbol("demo/Owner", "get", desc).equals(new Names.Symbol("A", "G", "([LB;I)LB;")));
            check(names.symbol("demo/Owner", "items", "[Ldemo/Item;").equals(new Names.Symbol("A", "F", "[LB;")));
            boolean tiny = text.contains("intermediary");
            var packed = mappingArchive(tiny ? "mappings/mappings.tiny" : "config/joined.tsrg", text);
            var request = new Inputs.Request(21, tiny ? "intermediary" : "srg", jar("", MAIN),
                List.of(), List.of(), file(pg.getBytes(java.nio.charset.StandardCharsets.UTF_8)), packed);
            var index = new Inputs(folder, request);
            check(index.digests.mappings().equals(packed.sha256()));
            check(names.symbol("demo/Owner", "get", desc).equals(index.names.symbol("demo/Owner", "get", desc)));
        }
        check(Names.read("official", pg, null, Set.of()).symbol("demo/Owner", "get", desc)
            .equals(new Names.Symbol("a", "g", "([Lb;I)Lb;")));
        invalid("AMBIGUOUS_MAPPING", () -> Names.read("official", pg + "demo.Item -> c:\n", null, Set.of()));
        invalid("MISSING_NAMESPACE_MAPPINGS", () -> Names.read("srg", pg, null, Set.of()));
    }

    private void test() throws Exception {
        mappings();
        TestDelivery.verify(folder);
        TestPasses.verify(folder);
        TestStartup.verify(folder);
        TestLambdas.verify(folder);
        TestLoading.verify(folder);
        visibility();
        var base = jar("", MAIN, "a/Owner", "a/Next");
        var helper = List.of(jar("", "a/Helper"));
        var inputs = index(21, base, List.of(), helper);
        var plans = Compiler.resolve(inputs, RULES, Map.of()).plans();
        check(plans.values().stream().allMatch(p -> p.status().equals("resolved")));
        check(plans.get("read").dependencyClasses().equals(Set.of("a/Helper")));
        var original = inputs.definition("a/Owner").sha256();
        check(Compiler.resolve(inputs, RULES, Map.of("a/Owner", original)).plans().equals(plans));
        refused(inputs, Map.of("a/Owner", "0".repeat(64)), Reason.OWNERSHIP_CONFLICT);
        refused(inputs, Map.of("a/Helper", "1".repeat(64)), Reason.HELPER_CONFLICT);
        refused(inputs, Collections.singletonMap("a/Helper", null), Reason.HELPER_CONFLICT);
        refused(index(21, base, List.of(), List.of()), Map.of(), Reason.MISSING_CLASS);
        var changed = jar("behavior", "a/Owner");
        refused(index(21, base, List.of(), List.of(changed)), Map.of(), Reason.AMBIGUOUS_CLASS);
        for (var entry : Map.of("ambiguous", Reason.AMBIGUOUS, "behavior", Reason.MISSING).entrySet()) {
            var patch = jar(entry.getKey(), "a/Owner");
            var patched = index(21, base, List.of(patch), helper);
            check(patched.definition("a/Owner").archive().equals(patch.sha256()));
            refused(patched, Map.of(), entry.getValue());
        }
        var linked = Compiler.run(inputs, RULES, true, Map.of());
        check(linked.manifest().emitted().keySet().equals(Set.of("a/Owner", "a/Next", MAIN)));
        check(linked.manifest().packageMembers().get("a/").equals(List.of("a/Helper", "a/Next", "a/Owner")));
        check(Compiler.run(inputs, RULES, false, Map.of()).classes().isEmpty());
        check(Compiler.run(inputs, RULES, true, Map.of(MAIN, "modified")).classes().keySet().equals(Set.of("a/Owner", "a/Next")));
        var conflict = Compiler.run(inputs, RULES, true, Map.of("a/Helper", "modified"));
        check(conflict.classes().keySet().equals(Set.of(MAIN)));
        // An edit that fails verification refuses itself and its dependents only.
        for (var bad : List.of(new InsnNode(FCONST_0), new FieldInsnNode(GETSTATIC, "a/Absent", "value", "La/Absent;"),
                Edit.helper("Startup", "begin", "(I)I"))) {
            var broken = family("read", "a/Owner", List.of(), e -> e.type.methods.get(0).instructions.insertBefore(
                e.type.methods.get(0).instructions.getLast(), bad));
            var result = Compiler.run(inputs, List.of(broken, NEXT, OTHER), true, Map.of());
            check(result.classes().keySet().equals(Set.of(MAIN)));
            check(result.manifest().capabilities().get(0).refusalReason().code() == Reason.UNVERIFIED);
            check(result.manifest().capabilities().get(1).refusalReason().code() == Reason.MISSING_PREREQUISITE);
        }

        // A loader can repeat straight-line code at the start of a method. A branch belongs to the method it was written for.
        for (boolean branch : List.of(false, true)) {
            var entry = new Family("entry", List.of(), List.of(new Edges("entry", ONE, p -> {
                var method = p.code("a/Owner").methods.get(0);
                return List.of(new Pass.Site("a/Owner", List.of(new Program.Point("a/Owner", method, Flow.entry(method))), List.of()));
            }, (site, e) -> {
                var rest = new LabelNode();
                var begin = Edit.helper("Startup", "begin", "()V");
                if (branch) e.enter(site.points().get(0), new InsnNode(ICONST_0), new JumpInsnNode(IFEQ, rest), begin, rest);
                else e.enter(site.points().get(0), begin);
            })));
            var plan = Compiler.resolve(inputs, List.of(entry), Map.of()).plans().get("entry");
            check(plan.refusalReason() == null && plan.movable().get("a/Owner").isEmpty() == branch);
        }

        var competing = family("second", "a/Owner", List.of(), e -> {});
        check(Compiler.resolve(inputs, List.of(ROOT, competing), Map.of()).plans().get("second").refusalReason().code()
             == Reason.OUTPUT_CONFLICT);
        invalid("UNRESOLVED_GRAPH", () -> Compiler.resolve(inputs, List.of(NEXT), Map.of()));
        invalid("DUPLICATE_CAPABILITY", () -> Compiler.resolve(inputs, List.of(ROOT, ROOT), Map.of()));
        invalid("JAVA_TARGET", () -> index(17, base, List.of(), helper));
        invalid("JAVA_TARGET", () -> index(26, base, List.of(), helper));
        for (int target : List.of(8, 16, 17)) {
            int major = target + 44;
            var old = jarAt(major, "", MAIN, "a/Owner", "a/Next");
            var classic = index(target, old, List.of(), List.of(jarAt(major, "", "a/Helper")));
            check(Compiler.resolve(classic, RULES, Map.of()).plans().get("read").refusalReason() == null);
            refused(index(target, old, List.of(), helper), Map.of(), Reason.JAVA_TARGET);
            check(new ClassReader(Compiler.run(classic, RULES, true, Map.of()).classes().get("a/Owner")).readInt(4) == major);
            invalid("JAVA_TARGET", () -> index(target - 1, old, List.of(), List.of()));
        }
        invalid("DIGEST_MISMATCH", () -> index(21, new Inputs.FileSpec(base.path(), "bad"), List.of(), helper));
        invalid("INVALID_ARCHIVE", () -> index(21, file(new byte[64]), List.of(), helper));
        byte[] zip = Files.readAllBytes(folder.resolve(base.path()));
        invalid("INVALID_ARCHIVE", () -> index(21, file(Arrays.copyOf(zip, zip.length-1)), List.of(), helper));
        System.out.println("Compiler checks passed: " + checks);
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
        var program = new Program(index(21, file(bytes.toByteArray()), List.of(), List.of()));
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
        packing();
        axial.link.TestMembers.run(Path.of(args[0]));
        axial.load.TestPlugins.verify();
        axial.runtime.TestPreparation.verify();
        new TestCompiler(Path.of(args[0])).test();
    }
}
