package axial;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.time.LocalDateTime;
import java.util.*;
import java.util.jar.*;
import java.util.zip.*;
import org.objectweb.asm.*;

import static org.objectweb.asm.Opcodes.*;

/** No filesystem writes. The parent owns publication and revalidation of the framed result. */
final class Delivery {
    static void send(String backend, Inputs.Request request, Compiler.Result result, byte[] manifest) throws Exception {
        var plan = result.manifest().capabilities().stream().filter(c -> c.id().equals("state_construction"))
            .findFirst().orElseThrow();
        if (plan.refusalReason() != null || result.classes().size() != 1) throw new IOException("UNAVAILABLE");
        byte[] jar = switch (backend) {
            case "vanilla" -> compose(request, result);
            case "fabric", "quilt", "forge", "neoforge" -> companion(backend, plan, result, manifest);
            default -> throw new IOException("UNKNOWN_LOADER");
        };
        var out = new DataOutputStream(System.out);
        out.writeInt(manifest.length);
        out.writeInt(jar.length);
        out.write(HexFormat.of().parseHex(Inputs.digest(jar)));
        out.write(manifest);
        out.write(jar);
        out.flush();
    }

    private static void write(ZipOutputStream zip, String name, byte[] bytes) throws IOException {
        var entry = new ZipEntry(name);
        entry.setTimeLocal(LocalDateTime.of(2000, 1, 1, 0, 0));
        zip.putNextEntry(entry);
        zip.write(bytes);
        zip.closeEntry();
    }

    private static byte[] compose(Inputs.Request request, Compiler.Result result) throws IOException {
        if (!request.patches().isEmpty()) throw new IOException("UNEXPECTED_OVERLAY");
        byte[] source;
        try (var stream = Files.newInputStream(Path.of(request.client().path()))) {
            source = stream.readNBytes((192 << 20) + 1);
        }
        if (!Inputs.digest(source).equals(request.client().sha256())) throw new IOException("DIGEST_MISMATCH");
        var bytes = new ByteArrayOutputStream();
        var remaining = new HashSet<>(result.classes().keySet());
        int count = 0;
        java.security.CodeSigner[] signers = null;
        try (var input = new JarInputStream(new ByteArrayInputStream(source), true);
             var zip = new ZipOutputStream(bytes)) {
            var signed = input.getManifest();
            if (signed == null) throw new IOException("UNSIGNED");
            var attributes = signed.getMainAttributes();
            if (attributes.getValue("Class-Path") != null || Boolean.parseBoolean(attributes.getValue("Multi-Release")))
                throw new IOException("UNSUPPORTED_LAYOUT");
            var clean = new Manifest();
            clean.getMainAttributes().putAll(attributes);
            var header = new ByteArrayOutputStream();
            clean.write(header);
            write(zip, JarFile.MANIFEST_NAME, header.toByteArray());
            for (JarEntry e; (e = input.getNextJarEntry()) != null;) {
                String name = e.getName();
                byte[] data = input.readAllBytes();
                if (name.matches("(?i)META-INF/[^/]+\\.(SF|RSA|DSA|EC)")) continue;
                if (name.endsWith(".class")) {
                    if (e.getCodeSigners() == null) throw new IOException("UNSIGNED_CLASS");
                    if (signers == null) signers = e.getCodeSigners();
                    else if (!Arrays.equals(signers, e.getCodeSigners())) throw new IOException("MIXED_SIGNERS");
                    count++;
                    String owner = name.substring(0, name.length() - 6);
                    if (remaining.remove(owner)) data = result.classes().get(owner);
                }
                write(zip, name, data);
            }
        }
        if (!remaining.isEmpty() || count == 0) throw new IOException("MISSING_OUTPUT");
        byte[] jar = bytes.toByteArray();
        try (var verify = new ZipInputStream(new ByteArrayInputStream(jar))) {
            for (ZipEntry e; (e = verify.getNextEntry()) != null;) {
                if (!e.getName().endsWith(".class")) continue;
                String name = e.getName().substring(0, e.getName().length() - 6);
                if (result.classes().containsKey(name) && !Arrays.equals(result.classes().get(name), verify.readAllBytes()))
                    throw new IOException("CLASS_MISMATCH");
                count--;
            }
        }
        if (count != 0) throw new IOException("CLASS_COUNT");
        return jar;
    }

    private static byte[] companion(String backend, Contracts.Capability plan, Compiler.Result result,
                                    byte[] manifest) throws IOException {
        boolean knot = backend.equals("fabric") || backend.equals("quilt");
        String owner = plan.ownedClasses().iterator().next();
        var content = new TreeMap<String, byte[]>();
        for (String type : List.of("Guard", knot ? "Knot" : "LaunchPlugin")) {
            String name = "axial/link/" + type + ".class";
            try (var stream = Delivery.class.getResourceAsStream("/adapters/" + name)) {
                content.put(name, stream.readAllBytes());
            }
        }
        content.put("axial/link/manifest.json", manifest);
        content.put("axial/link/state.bin", result.classes().get(owner));
        var contract = new ByteArrayOutputStream();
        try (var out = new DataOutputStream(contract)) {
            out.writeUTF(backend);
            out.writeUTF(owner);
            out.writeUTF(result.manifest().emitted().get(owner).sha256());
            var libraries = result.manifest().inputs().libraries();
            out.writeInt(libraries.size());
            for (String library : libraries) out.writeUTF(library);
            out.writeInt(plan.conflictContracts().size());
            for (var entry : plan.conflictContracts().entrySet()) {
                out.writeUTF(entry.getKey());
                out.writeUTF(entry.getValue().sha256());
            }
        }
        content.put("axial/link/contract.bin", contract.toByteArray());
        if (knot) {
            content.put("fabric.mod.json", """
                {"schemaVersion":1,"id":"axial_runtime","version":"1.0.0","environment":"client","mixins":["axial.mixins.json"]}
                """.getBytes(StandardCharsets.UTF_8));
            content.put("axial.mixins.json", """
                {"required":false,"minVersion":"0.8","package":"axial.boundary","plugin":"axial.link.Knot",
                 "compatibilityLevel":"JAVA_17","mixins":["States"]}
                """.getBytes(StandardCharsets.UTF_8));
            var writer = new ClassWriter(0);
            writer.visit(V17, ACC_PUBLIC | ACC_ABSTRACT | ACC_SUPER, "axial/boundary/States", null, "java/lang/Object", null);
            var mixin = writer.visitAnnotation("Lorg/spongepowered/asm/mixin/Mixin;", false);
            var targets = mixin.visitArray("value");
            targets.visit(null, Type.getObjectType(owner));
            targets.visitEnd();
            mixin.visit("remap", false);
            mixin.visitEnd();
            writer.visitEnd();
            content.put("axial/boundary/States.class", writer.toByteArray());
        } else {
            content.put("META-INF/MANIFEST.MF", "Manifest-Version: 1.0\r\nAutomatic-Module-Name: axial.runtime\r\n\r\n".getBytes(StandardCharsets.US_ASCII));
            content.put("META-INF/services/cpw.mods.modlauncher.serviceapi.ILaunchPluginService",
                        "axial.link.LaunchPlugin\n".getBytes(StandardCharsets.US_ASCII));
        }
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var entry : content.entrySet()) write(zip, entry.getKey(), entry.getValue());
        }
        return bytes.toByteArray();
    }
}
