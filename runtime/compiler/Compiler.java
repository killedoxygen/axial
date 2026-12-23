package axial;

import com.google.gson.*;
import org.objectweb.asm.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import static axial.Contracts.*;

public final class Compiler {
    private static final Gson JSON = new GsonBuilder().serializeNulls().disableHtmlEscaping()
        .setPrettyPrinting().create();

    record Output(String owner, String sha256, int length) {}
    record Manifest(int format, int javaTarget, String namespace, String compilerDigest,
                    Inputs.Digests inputs, List<Capability> capabilities,
                    Map<String, Output> emitted, Lambdas.Summary lambdas) {
        /** The document that travels with an artifact. */
        String json(Lambdas.Summary written) {
            return JSON.toJson(new Manifest(format, javaTarget, namespace, compilerDigest, inputs, capabilities, emitted, written)) + "\n";
        }
    }
    record Result(Manifest manifest, Map<String, byte[]> classes, Map<String, List<Pass.Proof>> proofs) {}

    /** Accepted plans and their verified classes. A refused edit also refuses its dependents. */
    record Resolution(Program program, Map<String, Capability> plans, Map<String, Map<String, byte[]>> classes, Map<String, List<Pass.Proof>> proofs) {}

    static Resolution resolve(Inputs inputs, List<Families.Family> rules) {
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

    static Result run(Inputs inputs, List<Families.Family> rules) throws Exception {
        var resolution = resolve(inputs, rules);
        var outputs = new TreeMap<String, Output>();
        var classes = new TreeMap<String, byte[]>();
        for (var owner : resolution.classes.entrySet()) for (var entry : owner.getValue().entrySet()) {
            byte[] data = entry.getValue();
            outputs.put(entry.getKey(), new Output(owner.getKey(), Inputs.digest(data), data.length));
            classes.put(entry.getKey(), data);
        }
        if (!classes.isEmpty()) helpers(resolution.program, inputs, classes, outputs);
        return new Result(new Manifest(2, inputs.java, inputs.namespace, compilerDigest(), inputs.digests,
            List.copyOf(resolution.plans.values()), outputs, null), classes, resolution.proofs);
    }

    // Include exactly the transitive closure of Axial helper classes
    // of references from accepted implementations, under a reserved package.
    private static void helpers(Program program, Inputs inputs, Map<String, byte[]> classes,
                                Map<String, Output> outputs) throws IOException {
        var pending = new ArrayDeque<byte[]>(classes.values());
        while (!pending.isEmpty()) {
            for (String name : Facts.named(new ClassReader(pending.remove()))) {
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

    private static String compilerDigest() throws Exception {
        var jar = Path.of(Compiler.class.getProtectionDomain().getCodeSource().getLocation().toURI());
        return Inputs.digest(Files.readAllBytes(jar));
    }

    private static void process(String... args) throws Exception {
        switch (args[0]) {
            case "deliver" -> {
                byte[] data = System.in.readNBytes((1 << 20) + 1);
                if (data.length > 1 << 20) throw new IOException("DOCUMENT_LIMIT");
                var spec = JSON.fromJson(new String(data, StandardCharsets.UTF_8), Inputs.Request.class);
                var inputs = new Inputs(Path.of(""), spec);
                Delivery.send(args[1], spec, inputs, run(inputs, Families.ALL));
            }
            case "loader" -> {
                byte[] source = Files.readAllBytes(Path.of(args[1]));
                if (!Inputs.digest(source).equals(args[2])) throw new IOException("DIGEST_MISMATCH");
                byte[] jar = Loaders.patch(source);
                var out = new DataOutputStream(System.out);
                out.writeInt(jar.length);
                out.write(HexFormat.of().parseHex(Inputs.digest(jar)));
                out.write(jar);
                out.flush();
            }
            case "watch" -> Watch.write(Path.of(args[1]), Path.of(args[2]));
            case "newer" -> Newer.check(Path.of(args[1]), Path.of(args[2]), Path.of(args[3]));
            case "table" -> Linked.table(Path.of(args[1]), Path.of(args[2]));
            case "image" -> Linked.image(Path.of(args[1]), Path.of(args[2]), args[3].split(File.pathSeparator));
            default -> throw new IllegalArgumentException("USAGE");
        }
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
