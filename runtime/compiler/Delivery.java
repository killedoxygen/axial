package axial;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.time.LocalDateTime;
import java.util.*;
import java.util.jar.*;
import java.util.zip.*;

/** Packs the original client with its compiled classes. */
final class Delivery {
    /** The launcher accepts no larger archive. */
    private static final int LIMIT = 96 << 20;
    static final String SIGNATURE = "(?i)META-INF/[^/]+\\.(SF|RSA|DSA|EC)";

    static byte[] make(Inputs.Request request, Inputs inputs, Compiler.Result result) throws IOException {
        if (result.classes().isEmpty()) throw new IOException("UNAVAILABLE");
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
}
