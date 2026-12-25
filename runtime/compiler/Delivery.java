package axial;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.security.MessageDigest;
import java.time.LocalDateTime;
import java.util.*;
import java.util.jar.*;
import java.util.zip.*;
import org.objectweb.asm.*;

import static org.objectweb.asm.Opcodes.*;

/** Packs the compiled classes for a backend. */
final class Delivery {
    /** The launcher accepts no larger archive. */
    private static final int LIMIT = 96 << 20;
    private static final int PROOF_LIMIT = 4096;
    static final String SIGNATURE = "(?i)META-INF/[^/]+\\.(SF|RSA|DSA|EC)";

    static byte[] make(String backend, Inputs.Request request, Inputs inputs, Compiler.Result result) throws Exception {
        if (result.classes().isEmpty()) throw new IOException("UNAVAILABLE");
        if (!backend.equals("vanilla")) return companion(backend, inputs, result);
        var lambdas = new Lambdas(inputs, result.classes());
        byte[] jar = compose(request, inputs, result, lambdas);
        if (jar.length <= LIMIT) return jar;
        lambdas.clear();
        return compose(request, inputs, result, lambdas);
    }

    static void write(ZipOutputStream zip, String name, byte[] bytes, boolean stored) throws IOException {
        var entry = new ZipEntry(name);
        entry.setTimeLocal(LocalDateTime.of(2000, 1, 1, 0, 0));
        if (stored) {
            var crc = new CRC32();
            crc.update(bytes);
            entry.setMethod(ZipEntry.STORED);
            entry.setSize(bytes.length);
            entry.setCrc(crc.getValue());
        }
        zip.putNextEntry(entry);
        zip.write(bytes);
        zip.closeEntry();
    }

    static byte[] compose(Inputs.Request request, Inputs inputs, Compiler.Result result, Lambdas lambdas) throws IOException {
        if (!request.patches().isEmpty()) throw new IOException("UNEXPECTED_OVERLAY");
        var classes = new TreeMap<>(result.classes());
        classes.putAll(lambdas.classes);
        byte[] source;
        try (var stream = Files.newInputStream(Path.of(request.client().path()))) {
            source = stream.readNBytes((192 << 20) + 1);
        }
        if (!Inputs.digest(source).equals(request.client().sha256())) throw new IOException("DIGEST_MISMATCH");
        var bytes = new ByteArrayOutputStream();
        var remaining = new TreeSet<>(classes.keySet());
        int count = 0;
        java.security.CodeSigner signer = null;
        String signature = null, block = null;
        boolean unsigned = false;
        try (var input = new JarInputStream(new ByteArrayInputStream(source), true);
             var zip = new ZipOutputStream(bytes)) {
            var signed = input.getManifest();
            if (signed == null) {
                signed = new Manifest();
                signed.getMainAttributes().put(Attributes.Name.MANIFEST_VERSION, "1.0");
            }
            var attributes = signed.getMainAttributes();
            if (attributes.getValue("Class-Path") != null || Boolean.parseBoolean(attributes.getValue("Multi-Release")))
                throw new IOException("UNSUPPORTED_LAYOUT");
            var clean = new Manifest();
            clean.getMainAttributes().putAll(attributes);
            var header = new ByteArrayOutputStream();
            clean.write(header);
            write(zip, JarFile.MANIFEST_NAME, header.toByteArray(), false);
            for (JarEntry e; (e = input.getNextJarEntry()) != null;) {
                String name = e.getName();
                byte[] data = input.readAllBytes();
                if (name.matches(SIGNATURE)) {
                    int dot = name.lastIndexOf('.');
                    String id = name.substring(0, dot).toUpperCase(Locale.ROOT);
                    if (name.substring(dot).equalsIgnoreCase(".SF")) {
                        if (signature != null) throw new IOException("MIXED_SIGNERS");
                        signature = id;
                    } else {
                        if (block != null) throw new IOException("MIXED_SIGNERS");
                        block = id;
                    }
                    continue;
                }
                if (name.endsWith(".class")) {
                    var signers = e.getCodeSigners();
                    if (signers == null) unsigned = true;
                    else if (signers.length != 1 || signer != null && !signer.equals(signers[0]))
                        throw new IOException("MIXED_SIGNERS");
                    else signer = signers[0];
                    count++;
                    String owner = name.substring(0, name.length() - 6);
                    if (remaining.remove(owner)) data = classes.get(owner);
                }
                write(zip, name, data, name.endsWith(".class"));
            }
            // The launcher authenticates the complete installed client. A disabled or
            // incomplete signature must never be treated as an unsigned archive.
            if (!Objects.equals(signature, block)) throw new IOException("INCOMPLETE_SIGNATURE");
            if (unsigned && (signature != null || signer != null || inputs.java != 8))
                throw new IOException("UNSIGNED_CLASS");
            if (!lambdas.order.isEmpty())
                write(zip, Startup.CLASSES, String.join("\n", lambdas.order).replace('/', '.').getBytes(StandardCharsets.UTF_8), false);
            for (String name : remaining) {
                if (inputs.definition(name) != null) throw new IOException("MISSING_OUTPUT");
                write(zip, name + ".class", classes.get(name), true);
                count++;
            }
        }
        if (count == 0) throw new IOException("MISSING_OUTPUT");
        byte[] jar = bytes.toByteArray();
        try (var verify = new ZipInputStream(new ByteArrayInputStream(jar))) {
            for (ZipEntry e; (e = verify.getNextEntry()) != null;) {
                if (!e.getName().endsWith(".class")) continue;
                String name = e.getName().substring(0, e.getName().length() - 6);
                if (classes.containsKey(name) && !Arrays.equals(classes.get(name), verify.readAllBytes()))
                    throw new IOException("CLASS_MISMATCH");
                count--;
            }
        }
        if (count != 0) throw new IOException("CLASS_COUNT");
        return jar;
    }

    private static byte[] companion(String backend, Inputs inputs, Compiler.Result result) throws Exception {
        boolean knot = backend.equals("fabric") || backend.equals("quilt");
        var plans = result.capabilities().stream()
            .filter(plan -> plan.refusalReason() == null && !plan.ownedClasses().isEmpty()
                && result.classes().keySet().containsAll(plan.ownedClasses())).toList();
        String service = "net/neoforged/neoforgespi/transformation/ClassProcessor", adapter = knot ? "Knot" : "Processor";
        if (!knot && inputs.definition(service) == null) {
            service = "cpw/mods/modlauncher/serviceapi/ILaunchPluginService";
            adapter = "LaunchPlugin";
        }
        var content = new TreeMap<String, byte[]>();
        var types = new ArrayList<>(List.of("Guard", "Guard$Group", "Guard$Proof", "Guard$Input", "Conflicts", "Members", "Members$1", adapter));
        if (adapter.equals("LaunchPlugin")) types.add("Modules");
        for (String type : types) {
            String name = "axial/link/" + type + ".class";
            try (var stream = Delivery.class.getResourceAsStream("/adapters/" + name)) {
                content.put(name, stream.readAllBytes());
            }
        }
        for (var entry : result.classes().entrySet()) {
            String name = entry.getKey();
            content.put(name.startsWith("axial/runtime/") ? name + ".class" : "axial/link/" + name + ".bin",
                entry.getValue());
        }
        var contract = new ByteArrayOutputStream();
        try (var out = new DataOutputStream(contract)) {
            out.writeUTF(backend);
            out.writeInt(inputs.libraries.size());
            for (String library : inputs.libraries) out.writeUTF(library);
            // A loader exposes one final class at a time, so each edited class stands alone. Capabilities state what they need.
            var parts = new HashMap<String, List<String>>();
            for (var plan : plans) parts.put(plan.id(), plan.ownedClasses().size() == 1 ? List.of(plan.id())
                : plan.ownedClasses().stream().map(owner -> plan.id() + ":" + owner).toList());
            out.writeInt(parts.values().stream().mapToInt(List::size).sum());
            for (var plan : plans) {
                int part = 0;
                for (String owner : plan.ownedClasses()) {
                    out.writeUTF(parts.get(plan.id()).get(part++));
                    var requires = plan.requires().stream().flatMap(id -> parts.get(id).stream()).toList();
                    out.writeInt(requires.size());
                    for (String id : requires) out.writeUTF(id);
                    out.writeUTF(owner);
                    out.writeUTF(result.emitted().get(owner).sha256());
                    var movable = plan.movable().get(owner);
                    out.writeInt(movable.size());
                    for (var method : movable.entrySet()) {
                        out.writeUTF(method.getKey());
                        out.writeInt(method.getValue().size());
                        for (var span : method.getValue()) for (int value : new int[] {span.from(), span.end(), span.length()}) out.writeInt(value);
                    }
                    var needed = plan.conflictContracts().entrySet().stream()
                        .filter(e -> e.getKey().equals(owner) || plan.dependencyClasses().contains(e.getKey())).toList();
                    out.writeInt(needed.size());
                    for (var entry : needed) {
                        out.writeUTF(entry.getKey());
                        out.writeUTF(entry.getValue().sha256());
                        var members = entry.getValue().members().values();
                        out.writeInt(members.size());
                        for (var member : members) {
                            out.writeUTF(member.name());
                            out.writeUTF(member.descriptor());
                        }
                    }
                    // Wider access changes nothing for a member that is public already.
                    var publicApi = needed.stream()
                        .filter(e -> e.getValue().members().values().stream().allMatch(member -> (member.access() & ACC_PUBLIC) != 0))
                        .map(Map.Entry::getKey).toList();
                    out.writeInt(publicApi.size());
                    for (String name : publicApi) out.writeUTF(name);
                }
            }
            for (var plan : plans) for (String owner : plan.ownedClasses()) for (var proof : result.proofs().getOrDefault(owner, List.of())) {
                if (proof.types().size() > PROOF_LIMIT) continue;
                out.writeBoolean(true);
                out.writeUTF(owner);
                out.writeUTF(proof.id());
                out.writeInt(proof.types().size());
                var hash = MessageDigest.getInstance("SHA-256");
                for (String name : proof.types()) {
                    out.writeUTF(name);
                    hash.update(inputs.definition(name).bytes());
                }
                out.writeUTF(HexFormat.of().formatHex(hash.digest()));
            }
            out.writeBoolean(false);
        }
        content.put("axial/link/contract.bin", contract.toByteArray());
        if (knot) {
            content.put("fabric.mod.json", """
                {"schemaVersion":1,"id":"axial_runtime","version":"1.0.0","environment":"client","mixins":["axial.mixins.json"]}
                """.getBytes(StandardCharsets.UTF_8));
            // A mixin only takes targets of its own kind.
            var names = new ArrayList<String>();
            for (int kind : new int[] {0, ACC_INTERFACE}) {
                var owners = plans.stream().flatMap(plan -> plan.ownedClasses().stream())
                    .filter(owner -> (new ClassReader(result.classes().get(owner)).getAccess() & ACC_INTERFACE) == kind).toList();
                if (owners.isEmpty()) continue;
                String name = kind == 0 ? "Classes" : "Interfaces";
                var writer = new ClassWriter(0);
                writer.visit(V1_8, ACC_PUBLIC | ACC_ABSTRACT | (kind == 0 ? ACC_SUPER : kind), "axial/boundary/" + name, null, "java/lang/Object", null);
                var mixin = writer.visitAnnotation("Lorg/spongepowered/asm/mixin/Mixin;", false);
                var targets = mixin.visitArray("value");
                for (String owner : owners) targets.visit(null, Type.getObjectType(owner));
                targets.visitEnd();
                mixin.visit("remap", false);
                mixin.visitEnd();
                writer.visitEnd();
                content.put("axial/boundary/" + name + ".class", writer.toByteArray());
                names.add("\"" + name + "\"");
            }
            content.put("axial.mixins.json", ("""
                {"required":false,"minVersion":"0.8","package":"axial.boundary","plugin":"axial.link.Knot",
                 "compatibilityLevel":"JAVA_8","priority":1,"mixins":[""" + String.join(",", names) + "]}\n").getBytes(StandardCharsets.UTF_8));
        } else {
            content.put("META-INF/MANIFEST.MF", "Manifest-Version: 1.0\r\nAutomatic-Module-Name: axial.runtime\r\n\r\n".getBytes(StandardCharsets.US_ASCII));
            content.put("META-INF/services/" + service.replace('/', '.'), ("axial.link." + adapter + "\n").getBytes(StandardCharsets.US_ASCII));
        }
        return zipped(content);
    }

    private static byte[] zipped(Map<String, byte[]> content) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var entry : content.entrySet()) write(zip, entry.getKey(), entry.getValue(), false);
        }
        return bytes.toByteArray();
    }
}
