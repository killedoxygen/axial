package axial;

import java.io.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.tree.ClassNode;

/** Build-only view of one verified client. No game classes are loaded. */
final class Client {
    private final Path root;
    private final Map<String, ClassNode> classes = new HashMap<>();

    Client(Path root) {
        this.root = root;
    }

    ClassNode read(String name) throws IOException {
        var node = classes.get(name);
        if (node != null) return node;
        var bytes = Files.readAllBytes(root.resolve(name + ".class"));
        node = new ClassNode();
        new ClassReader(bytes).accept(node, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        if (!name.equals(node.name)) throw new IOException("Wrong class for " + name);
        classes.put(name, node);
        return node;
    }

    private static void verify(InputStream in, String algorithm, String expected, String name) throws Exception {
        var digest = MessageDigest.getInstance(algorithm);
        new DigestInputStream(in, digest).transferTo(OutputStream.nullOutputStream());
        if (!HexFormat.of().formatHex(digest.digest()).equals(expected))
            throw new IOException("Digest mismatch for " + name);
    }

    private void compile(String[] row) throws Exception {
        String title = row[6].split(",")[0];
        var screen = Screens.resolve(this, pinned(title), pinned(row[7]), wrapper(row));
        row[5] = screen.binding();
        row[6] = title + "," + screen.returns();
    }

    private ClassNode pinned(String pin) throws Exception {
        String[] parts = pin.split(":", -1);
        if (parts.length != 2) throw new IOException("Missing class pin");
        try (var in = Files.newInputStream(root.resolve(parts[0] + ".class"))) {
            verify(in, "SHA-256", parts[1], parts[0]);
        }
        return read(parts[0]);
    }

    private static boolean wrapper(String[] row) {
        return row[3].equals("net.minecraft.launchwrapper.Launch");
    }

    private static void analyze(Path jar, String[] row) throws Exception {
        try (var in = Files.newInputStream(jar)) {
            verify(in, "SHA-1", row[4], row[0]);
        }
        try (var zip = FileSystems.newFileSystem(jar)) {
            new Client(zip.getPath("/")).compile(row);
        }
    }

    public static void main(String[] args) throws Exception {
        Path classes = Path.of(args[0]);
        var output = new StringBuilder();
        var ids = new HashSet<String>();
        for (String line : Files.readAllLines(Path.of(args[1]))) {
            String[] row = line.split("\t", -1);
            String id = row[0];
            if (row.length != 19 || !id.matches("[0-9]+(\\.[0-9]+)+") || !ids.add(id))
                throw new IOException("Invalid or duplicate release " + id);
            try {
                if (args.length == 4) analyze(Path.of(args[3]).resolve(id + ".jar"), row);
                var screen = new Target.Screen(row[5].split(","));
                if (wrapper(row)) {
                    if (!screen.classic) throw new IOException("Unexpected LaunchWrapper screen");
                } else Canvas.emit(screen, classes);
            } catch (Exception failure) {
                throw new IOException("Cannot bind " + id, failure);
            }
            String generated = String.join("\t", row);
            if (!generated.equals(line)) System.err.println("Screen binding changed for " + id);
            output.append(generated).append('\n');
        }
        Files.writeString(Path.of(args[2]), output);
    }
}
