package axial;

import com.google.gson.Gson;
import org.objectweb.asm.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;

import static axial.Contracts.*;

public final class Compiler {
    record Output(String owner, String sha256) {}
    record Result(List<Capability> capabilities, Map<String, Output> emitted, Map<String, byte[]> classes,
                  Map<String, List<Pass.Proof>> proofs) {}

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
            outputs.put(entry.getKey(), new Output(owner.getKey(), Inputs.digest(data)));
            classes.put(entry.getKey(), data);
        }
        if (!classes.isEmpty()) helpers(resolution.program, inputs, classes, outputs);
        return new Result(List.copyOf(resolution.plans.values()), outputs, classes, resolution.proofs);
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
                    outputs.put(name, new Output("runtime", Inputs.digest(data)));
                    pending.add(data);
                }
            }
        }
    }

    /** The parent owns publication. */
    private static void send(byte[] jar) throws IOException {
        var out = new DataOutputStream(System.out);
        out.writeInt(jar.length);
        out.write(HexFormat.of().parseHex(Inputs.digest(jar)));
        out.write(jar);
        out.flush();
    }

    private static void process(String... args) throws Exception {
        switch (args[0]) {
            case "deliver" -> {
                var request = new Gson().fromJson(Files.readString(Path.of(args[2])), Inputs.Request.class);
                var inputs = new Inputs(Path.of(""), request);
                send(Delivery.make(args[1], request, inputs, run(inputs, Families.ALL)));
            }
            case "loader" -> {
                byte[] source = Files.readAllBytes(Path.of(args[1]));
                if (!Inputs.digest(source).equals(args[2])) throw new IOException("DIGEST_MISMATCH");
                send(Loaders.patch(source));
            }
            case "watch" -> Watch.write(Path.of(args[1]), Path.of(args[2]));
            case "newer" -> Newer.check(Path.of(args[1]), Path.of(args[2]), Path.of(args[3]));
            case "table" -> Linked.table(Path.of(args[1]), Path.of(args[2]));
            case "image" -> Linked.image(Path.of(args[1]), Path.of(args[2]), List.of(args[3].split(File.pathSeparator)),
                List.of(args[4].split(File.pathSeparator)), Linked.sources(Integer.getInteger("axial.java")));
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
