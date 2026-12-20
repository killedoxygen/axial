package axial;

import com.google.gson.*;
import org.objectweb.asm.ClassReader;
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
                    Map<String, Output> emitted, Map<String, List<String>> packageMembers) {}
    record Result(Manifest manifest, Map<String, byte[]> classes) {}

    static Map<String, Capability> resolve(Inputs inputs, List<Families.Family> rules,
                                           Map<String, String> observed) {
        var plans = new LinkedHashMap<String, Capability>();
        var owners = new HashSet<String>();
        var pending = new ArrayList<>(rules);
        while (!pending.isEmpty()) {
            int before = pending.size();
            for (var iterator = pending.iterator(); iterator.hasNext();) {
                var rule = iterator.next();
                if (plans.containsKey(rule.id())) throw new IllegalArgumentException("DUPLICATE_CAPABILITY");
                if (!plans.keySet().containsAll(rule.requires())) continue;
                iterator.remove();
                var scope = new Contracts(inputs);
                String adapter = null;
                Refusal refusal = null;
                try {
                    for (String id : rule.requires())
                        if (plans.get(id).refusalReason() != null) throw new Refused(Reason.MISSING_PREREQUISITE, id);
                    adapter = rule.resolver().apply(scope);
                    for (var entry : scope.contracts.entrySet()) {
                        String name = entry.getKey();
                        if (observed.containsKey(name) && !entry.getValue().sha256().equals(observed.get(name)))
                            throw new Refused(scope.owned.contains(name) ? Reason.OWNERSHIP_CONFLICT : Reason.HELPER_CONFLICT, name);
                    }
                    for (String name : scope.owned)
                        if (owners.contains(name)) throw new Refused(Reason.OUTPUT_CONFLICT, name);
                    owners.addAll(scope.owned);
                } catch (Refused rejected) {
                    refusal = rejected.reason;
                }
                plans.put(rule.id(), scope.result(rule.id(), rule.requires(), adapter, refusal));
            }
            if (before == pending.size()) throw new IllegalArgumentException("UNRESOLVED_GRAPH");
        }
        return plans;
    }

    static Result run(Inputs inputs, List<Families.Family> rules, boolean compile,
                      Map<String, String> observed) throws Exception {
        var plans = resolve(inputs, rules, observed);
        var outputs = new TreeMap<String, Output>();
        var classes = new TreeMap<String, byte[]>();
        var packages = new TreeMap<String, List<String>>();
        for (var rule : rules) {
            Capability plan = plans.get(rule.id());
            if (!compile || plan.refusalReason() != null || rule.emitter() == null) continue;
            var emitted = rule.emitter().emit(inputs, plan.adapterFamily());
            if (!emitted.keySet().equals(plan.ownedClasses())) throw new IOException("INCOMPLETE_OWNERSHIP");
            for (var entry : emitted.entrySet()) {
                String name = entry.getKey();
                byte[] data = entry.getValue();
                ClassReader reader = new ClassReader(data);
                if (!name.equals(reader.getClassName()) || reader.readUnsignedShort(6) != inputs.java + 44)
                    throw new IOException("INVALID_EMISSION");
                outputs.put(name, new Output(plan.id(), Inputs.digest(data), data.length));
                classes.put(name, data);
                packages.computeIfAbsent(packageOf(name), pkg ->
                    inputs.types().stream().filter(n -> packageOf(n).equals(pkg)).toList());
            }
        }
        return new Result(new Manifest(1, inputs.java, inputs.namespace, compilerDigest(), inputs.digests,
            List.copyOf(plans.values()), outputs, packages), classes);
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
            Delivery.send(args[1], spec, result, (JSON.toJson(result.manifest) + "\n").getBytes(java.nio.charset.StandardCharsets.UTF_8));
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
        String json = JSON.toJson(result.manifest) + "\n";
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
            System.out.println(plan.id() + " " + (plan.refusalReason() == null ? plan.adapterFamily() : plan.refusalReason()));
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
