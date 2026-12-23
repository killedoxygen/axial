package axial;

import com.google.gson.*;
import org.objectweb.asm.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;

import static axial.Contracts.*;
import static java.nio.file.StandardOpenOption.CREATE_NEW;

public final class Compiler {
    private static final Gson JSON = new GsonBuilder().serializeNulls().disableHtmlEscaping()
        .setPrettyPrinting().create();

    record Output(String owner, String sha256, int length) {}
    record Manifest(int format, int javaTarget, String namespace, String compilerDigest,
                    Inputs.Digests inputs, List<Capability> capabilities,
                    Map<String, Output> emitted, Map<String, List<String>> packageMembers, Lambdas.Summary lambdas) {
        /** The document that travels with an artifact. */
        String json(Lambdas.Summary written) {
            return JSON.toJson(new Manifest(format, javaTarget, namespace, compilerDigest, inputs, capabilities, emitted, packageMembers, written)) + "\n";
        }
    }
    record Result(Manifest manifest, Map<String, byte[]> classes, Map<String, List<Pass.Proof>> proofs) {}

    /** Accepted plans and their verified classes. A refused edit also refuses its dependents. */
    record Resolution(Program program, Map<String, Capability> plans, Map<String, Map<String, byte[]>> classes, Map<String, List<Pass.Proof>> proofs) {}

    static Resolution resolve(Inputs inputs, List<Families.Family> rules, Map<String, String> observed) {
        var program = new Program(inputs);
        var plans = new LinkedHashMap<String, Capability>();
        var classes = new HashMap<String, Map<String, byte[]>>();
        var proofs = new TreeMap<String, List<Pass.Proof>>();
        var owners = new HashSet<String>();
        var pending = new ArrayList<>(rules);
        while (!pending.isEmpty()) {
            int before = pending.size();
            for (var iterator = pending.iterator(); iterator.hasNext();) {
                var rule = iterator.next();
                if (plans.containsKey(rule.id())) throw new IllegalArgumentException("DUPLICATE_CAPABILITY");
                if (!plans.keySet().containsAll(rule.requires())) continue;
                iterator.remove();
                var scope = new Contracts(inputs, program);
                String adapter = null;
                Refusal refusal = null;
                try {
                    for (String id : rule.requires())
                        if (plans.get(id).refusalReason() != null) throw new Refused(Reason.MISSING_PREREQUISITE, id);
                    adapter = rule.edit(scope);
                    var owned = scope.edits.keySet();
                    for (var entry : scope.boundaries.entrySet()) {
                        String name = entry.getKey();
                        if (observed.containsKey(name) && !entry.getValue().sha256().equals(observed.get(name)))
                            throw new Refused(owned.contains(name) ? Reason.OWNERSHIP_CONFLICT : Reason.HELPER_CONFLICT, name);
                    }
                    for (String name : owned)
                        if (owners.contains(name)) throw new Refused(Reason.OUTPUT_CONFLICT, name);
                    var emitted = new TreeMap<String, byte[]>();
                    for (var edit : scope.edits.entrySet())
                        emitted.put(edit.getKey(), Emitter.emit(program, inputs.definition(edit.getKey()).bytes(), edit.getValue().type));
                    owners.addAll(owned);
                    proofs.putAll(scope.proofs);
                    classes.put(rule.id(), emitted);
                } catch (Refused rejected) {
                    refusal = rejected.reason;
                }
                plans.put(rule.id(), scope.result(rule.id(), rule.requires(), adapter, refusal));
            }
            if (before == pending.size()) throw new IllegalArgumentException("UNRESOLVED_GRAPH");
        }
        return new Resolution(program, plans, classes, proofs);
    }

    static Result run(Inputs inputs, List<Families.Family> rules, boolean compile,
                      Map<String, String> observed) throws Exception {
        var resolution = resolve(inputs, rules, observed);
        var outputs = new TreeMap<String, Output>();
        var classes = new TreeMap<String, byte[]>();
        var packages = new TreeMap<String, List<String>>();
        if (compile) for (var owner : resolution.classes.entrySet()) {
            for (var entry : owner.getValue().entrySet()) {
                String name = entry.getKey();
                byte[] data = entry.getValue();
                outputs.put(name, new Output(owner.getKey(), Inputs.digest(data), data.length));
                classes.put(name, data);
                packages.computeIfAbsent(packageOf(name), pkg ->
                    inputs.types().stream().filter(n -> packageOf(n).equals(pkg)).toList());
            }
        }
        if (!classes.isEmpty()) helpers(resolution.program, inputs, classes, outputs);
        return new Result(new Manifest(2, inputs.java, inputs.namespace, compilerDigest(), inputs.digests,
            List.copyOf(resolution.plans.values()), outputs, packages, null), classes, resolution.proofs);
    }

    // Include exactly the transitive closure of Axial helper classes
    // of references from accepted implementations, under a reserved package.
    private static void helpers(Program program, Inputs inputs, Map<String, byte[]> classes,
                                Map<String, Output> outputs) throws IOException {
        var pending = new ArrayDeque<byte[]>(classes.values());
        while (!pending.isEmpty()) {
            var reader = new ClassReader(pending.remove());
            var buffer = new char[reader.getMaxStringLength()];
            for (int i = 1; i < reader.getItemCount(); i++) {
                int offset = reader.getItem(i);
                if (offset == 0 || reader.readByte(offset - 1) != 7) continue;
                String name = reader.readUTF8(offset, buffer);
                if (!name.startsWith("axial/runtime/") || classes.containsKey(name)) continue;
                if (inputs.definition(name) != null) throw new IOException("HELPER_CONFLICT");
                try (var source = Compiler.class.getResourceAsStream("/" + name + ".class")) {
                    if (source == null) throw new IOException("MISSING_HELPER");
                    byte[] data = source.readAllBytes();
                    if (name.equals("axial/runtime/Speech")) data = Speech.bind(program, data);
                    ClassReader helper = new ClassReader(data);
                    if (!helper.getClassName().equals(name) || helper.readUnsignedShort(6) > inputs.java + 44)
                        throw new IOException("INVALID_HELPER");
                    try {
                        if (!Emitter.verify(program, data, method -> true).isEmpty()) throw new IOException("INVALID_HELPER");
                    } catch (Exception invalid) {
                        throw new IOException("INVALID_HELPER", invalid);
                    }
                    classes.put(name, data);
                    outputs.put(name, new Output("runtime", Inputs.digest(data), data.length));
                    pending.add(data);
                }
            }
        }
    }

    private static String packageOf(String name) { return name.substring(0, name.lastIndexOf('/') + 1); }

    private static String compilerDigest() throws Exception {
        var jar = Path.of(Compiler.class.getProtectionDomain().getCodeSource().getLocation().toURI());
        return Inputs.digest(Files.readAllBytes(jar));
    }

    private static void process(String[] args) throws Exception {
        if (args.length == 2 && args[0].equals("deliver")) {
            byte[] data = System.in.readNBytes((1 << 20) + 1);
            if (data.length > 1 << 20) throw new IOException("DOCUMENT_LIMIT");
            var spec = JSON.fromJson(new String(data, java.nio.charset.StandardCharsets.UTF_8), Inputs.Request.class);
            var inputs = new Inputs(Path.of(""), spec);
            var result = run(inputs, Families.ALL, true, Map.of());
            Delivery.send(args[1], spec, inputs, result);
            return;
        }
        if (args.length == 3 && args[0].equals("loader")) {
            byte[] source = Files.readAllBytes(Path.of(args[1]));
            if (!Inputs.digest(source).equals(args[2])) throw new IOException("DIGEST_MISMATCH");
            byte[] jar = Loaders.patch(source);
            var out = new DataOutputStream(System.out);
            out.writeInt(jar.length);
            out.write(HexFormat.of().parseHex(Inputs.digest(jar)));
            out.write(jar);
            out.flush();
            return;
        }
        if (args.length == 3 && args[0].equals("watch")) {
            Watch.write(Path.of(args[1]), Path.of(args[2]));
            return;
        }
        if (args.length == 4 && args[0].equals("newer")) {
            Newer.check(Path.of(args[1]), Path.of(args[2]), Path.of(args[3]));
            return;
        }
        if (args.length >= 3 && args[0].equals("table")) {
            Linked.table(Path.of(args[1]), Path.of(args[2]));
            return;
        }
        if (args.length >= 4 && args[0].equals("image")) {
            Linked.image(Path.of(args[1]), Path.of(args[2]), args[3].split(File.pathSeparator));
            return;
        }
        if (args.length < 2 || !Set.of("inspect", "compile", "verify").contains(args[0]))
            throw new IllegalArgumentException("USAGE");
        boolean inspect = args[0].equals("inspect"), verify = args[0].equals("verify");
        int count = inspect ? 2 : 3;
        if (args.length != count && args.length != count + 1) throw new IllegalArgumentException("USAGE");
        var request = Path.of(args[1]).toAbsolutePath();
        Inputs inputs = new Inputs(request.getParent(), JSON.fromJson(read(request), Inputs.Request.class));
        // A sparse map describes differences from the verified base. Null means missing.
        var observed = new TreeMap<String, String>();
        if (args.length > count) {
            JsonObject changes = JsonParser.parseString(read(Path.of(args[count]))).getAsJsonObject();
            for (var e : changes.entrySet())
                observed.put(e.getKey(), e.getValue().isJsonNull() ? null : e.getValue().getAsString());
        }
        Result result = run(inputs, Families.ALL, !inspect, observed);
        String json = result.manifest.json(null);
        if (inspect) {
            System.out.print(json);
            return;
        }
        Path output = Path.of(args[2]);
        Path file = output.resolve("manifest.json");
        if (verify) {
            if (!read(file).equals(json)) throw new IOException("MANIFEST_MISMATCH");
            try (var paths = Files.walk(output)) {
                var files = new HashSet<Path>();
                files.add(file);
                for (String name : result.classes.keySet()) files.add(output.resolve("classes/" + name + ".class"));
                for (var path : (Iterable<Path>) paths::iterator) {
                    if (Files.isSymbolicLink(path) || (!Files.isDirectory(path) && !files.remove(path)))
                        throw new IOException("UNEXPECTED_OUTPUT");
                }
                if (!files.isEmpty()) throw new IOException("MISSING_OUTPUT");
            }
        } else Files.createDirectory(output);
        for (var entry : result.classes.entrySet()) {
            Path path = output.resolve("classes").resolve(entry.getKey() + ".class");
            if (verify) {
                if (Files.size(path) != entry.getValue().length || !Arrays.equals(entry.getValue(), Files.readAllBytes(path)))
                    throw new IOException("CLASS_MISMATCH");
            } else {
                Files.createDirectories(path.getParent());
                Files.write(path, entry.getValue(), CREATE_NEW);
            }
        }
        if (!verify) Files.writeString(file, json, CREATE_NEW);
        for (Capability plan : result.manifest.capabilities)
            System.out.println(plan.id() + " " + (plan.refusalReason() == null ? plan.adapter() : plan.refusalReason()));
    }

    private static String read(Path file) throws IOException {
        if (Files.size(file) > 16L << 20) throw new IOException("DOCUMENT_LIMIT");
        return Files.readString(file);
    }

    public static void main(String[] args) {
        try {
            process(args);
        } catch (Exception failure) {
            String detail = String.valueOf(failure.getMessage());
            System.err.println(detail.matches("[A-Z_]+") ? detail : "INVALID_INPUT (" + failure.getClass().getSimpleName() + ")");
            System.exit(1);
        }
    }
}
