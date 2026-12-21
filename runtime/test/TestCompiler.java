package axial;

import axial.runtime.Packing;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

import org.objectweb.asm.*;
import static axial.Contracts.*;
import static axial.Families.Family;
import static org.objectweb.asm.Opcodes.*;

/** Small generated archives exercise the production index, resolver, and refusal boundaries. */
public final class TestCompiler {
    private static final String MAIN = "net/minecraft/client/main/Main";
    private static final Family ROOT = new Family("read", List.of(), c -> {
        c.owner("a/Owner");
        c.hierarchy("a/Owner", "java/lang/Object");
        var field = c.field("a/Owner", "count", ACC_PRIVATE, "I");
        var method = c.method("a/Owner", "read", ACC_PUBLIC, "()I", "(I)I");
        c.reads("a/Owner", method, "a/Owner", field);
        c.type("a/Helper");
        return "direct";
    });
    private static final Family NEXT = new Family("next", List.of("read"), c -> "next");
    private static final Family OTHER = new Family("other", List.of(), c -> c.owner(MAIN).name);
    private static final List<Family> RULES = List.of(NEXT, ROOT, OTHER);
    private final Path folder;
    private int checks;

    private TestCompiler(Path folder) { this.folder = folder; }

    private static byte[] type(String name, String change) {
        ClassWriter writer = new ClassWriter(0);
        String parent = change.equals("parent") ? "a/Base" : "java/lang/Object";
        int flags = change.equals("class-access") ? ACC_FINAL : ACC_PUBLIC;
        String[] interfaces = change.equals("interface") ? new String[]{"java/io/Serializable"} : null;
        writer.visit(V21, flags, name, null, parent, interfaces);
        int field = change.equals("field-access") ? ACC_PUBLIC : ACC_PRIVATE;
        String desc = change.equals("field-type") ? "F" : "I";
        writer.visitField(field, "count", desc, null, null).visitEnd();
        for (String signature : List.of("()I", "(I)I")) {
            if (signature.equals("(I)I") && !change.equals("ambiguous")) continue;
            int access = change.equals("method-access") ? ACC_PRIVATE : ACC_PUBLIC;
            var method = writer.visitMethod(access, "read", change.equals("method-type") ? "(II)I" : signature, null, null);
            method.visitCode();
            if (change.equals("behavior") || desc.equals("F")) method.visitInsn(ICONST_0);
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
        var plans = Compiler.resolve(inputs, RULES, changed);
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
        TestDiscovery.verify(folder);
        var base = jar("", MAIN, "a/Owner");
        var helper = List.of(jar("", "a/Helper"));
        var inputs = index(21, base, List.of(), helper);
        var plans = Compiler.resolve(inputs, RULES, Map.of());
        check(plans.values().stream().allMatch(p -> p.status().equals("resolved")));
        check(plans.get("read").relationships().size() == 1);
        check(plans.get("read").dependencyClasses().equals(Set.of("a/Helper")));
        var original = inputs.definition("a/Owner").sha256();
        check(Compiler.resolve(inputs, RULES, Map.of("a/Owner", original)).equals(plans));
        refused(inputs, Map.of("a/Owner", "0".repeat(64)), Reason.OWNERSHIP_CONFLICT);
        refused(inputs, Map.of("a/Helper", "1".repeat(64)), Reason.HELPER_CONFLICT);
        refused(inputs, Collections.singletonMap("a/Helper", null), Reason.HELPER_CONFLICT);
        refused(index(21, base, List.of(), List.of()), Map.of(), Reason.MISSING_CLASS);
        var changed = jar("behavior", "a/Owner");
        refused(index(21, base, List.of(), List.of(changed)), Map.of(), Reason.AMBIGUOUS_CLASS);
        for (var entry : Map.of("ambiguous", Reason.AMBIGUOUS_MEMBER, "parent", Reason.HIERARCHY,
                "class-access", Reason.ACCESS, "interface", Reason.HIERARCHY,
                "method-access", Reason.ACCESS, "field-access", Reason.ACCESS, "field-type", Reason.DESCRIPTOR,
                "method-type", Reason.DESCRIPTOR, "behavior", Reason.BEHAVIOR).entrySet()) {
            var patch = jar(entry.getKey(), "a/Owner");
            var patched = index(21, base, List.of(patch), helper);
            check(patched.definition("a/Owner").archive().equals(patch.sha256()));
            refused(patched, Map.of(), entry.getValue());
        }
        var emitting = new Family("read", List.of(), ROOT.resolver(),
            (i, adapter) -> Map.of("a/Owner", type("a/Owner", "behavior")));
        var rules = List.of(emitting, NEXT, OTHER);
        var linked = Compiler.run(inputs, rules, true, Map.of());
        check(linked.manifest().emitted().keySet().equals(Set.of("a/Owner")));
        check(linked.manifest().packageMembers().get("a/").equals(List.of("a/Helper", "a/Owner")));
        check(Compiler.run(inputs, rules, false, Map.of()).classes().isEmpty());
        check(Compiler.run(inputs, rules, true, Map.of("a/Helper", "modified")).classes().isEmpty());
        check(Compiler.run(inputs, rules, true, Map.of(MAIN, "modified")).classes().size() == 1);
        var independent = new Family("separate", List.of(), OTHER.resolver(),
            (i, adapter) -> Map.of(MAIN, type(MAIN, "")));
        var combined = List.of(emitting, NEXT, independent);
        check(Compiler.run(inputs, combined, true, Map.of()).classes().size() == 2);
        var conflict = Compiler.run(inputs, combined, true, Map.of("a/Helper", "modified"));
        check(conflict.classes().keySet().equals(Set.of(MAIN)));
        check(conflict.manifest().capabilities().get(1).refusalReason().code() == Reason.MISSING_PREREQUISITE);
        var partial = new Family("read", List.of(), ROOT.resolver(), (i, adapter) -> Map.of());
        invalid("INCOMPLETE_OWNERSHIP", () -> Compiler.run(inputs, List.of(partial), true, Map.of()));
        var wrong = new Family("read", List.of(), ROOT.resolver(),
            (i, adapter) -> Map.of("a/Owner", type("a/Different", "")));
        invalid("INVALID_EMISSION", () -> Compiler.run(inputs, List.of(wrong), true, Map.of()));

        var competing = new Family("second", List.of(), c -> c.owner("a/Owner").name);
        check(Compiler.resolve(inputs, List.of(ROOT, competing), Map.of()).get("second").refusalReason().code()
             == Reason.OUTPUT_CONFLICT);
        invalid("UNRESOLVED_GRAPH", () -> Compiler.resolve(inputs, List.of(NEXT), Map.of()));
        invalid("DUPLICATE_CAPABILITY", () -> Compiler.resolve(inputs, List.of(ROOT, ROOT), Map.of()));
        invalid("JAVA_TARGET", () -> index(17, base, List.of(), helper));
        invalid("JAVA_TARGET", () -> index(26, base, List.of(), helper));
        for (int target : List.of(8, 16, 17)) {
            int major = target + 44;
            var old = jarAt(major, "", MAIN, "a/Owner");
            var classic = index(target, old, List.of(), List.of(jarAt(major, "", "a/Helper")));
            check(Compiler.resolve(classic, RULES, Map.of()).get("read").refusalReason() == null);
            refused(index(target, old, List.of(), helper), Map.of(), Reason.JAVA_TARGET);
            invalid("INVALID_EMISSION", () -> Compiler.run(classic, rules, true, Map.of()));
            invalid("JAVA_TARGET", () -> index(target - 1, old, List.of(), List.of()));
        }
        invalid("INVALID_EMISSION", () -> Compiler.run(index(21, jarAt(V1_8, "", MAIN),
            List.of(), List.of()), List.of(independent), true, Map.of()));
        invalid("DIGEST_MISMATCH", () -> index(21, new Inputs.FileSpec(base.path(), "bad"), List.of(), helper));
        invalid("INVALID_ARCHIVE", () -> index(21, file(new byte[64]), List.of(), helper));
        byte[] zip = Files.readAllBytes(folder.resolve(base.path()));
        invalid("INVALID_ARCHIVE", () -> index(21, file(Arrays.copyOf(zip, zip.length-1)), List.of(), helper));
        System.out.println("Compiler checks passed: " + checks);
    }

    private static void visibility() {
        var caller = new org.objectweb.asm.tree.ClassNode();
        var source = new org.objectweb.asm.tree.ClassNode();
        caller.name = "level/Traversal";
        source.name = "shapes/Voxel";
        Methods.accessible(caller, source, ACC_PUBLIC, "min");
        for (int flags : new int[]{ACC_PRIVATE, ACC_PROTECTED, 0}) {
            try {
                Methods.accessible(caller, source, flags, "shape");
                throw new AssertionError("inaccessible shape");
            } catch (Refused refusal) {
                assert refusal.reason.code() == Reason.ACCESS;
            }
        }
        caller.name = "shapes/Queries";
        Methods.accessible(caller, source, ACC_PROTECTED, "shape");
        source.nestHostClass = caller.name;
        caller.nestMembers = List.of(source.name);
        Methods.accessible(caller, source, ACC_PRIVATE, "data");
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
        visibility();
        packing();
        axial.link.TestMembers.run();
        axial.runtime.TestPreparation.verify();
        new TestCompiler(Path.of(args[0])).test();
    }
}
