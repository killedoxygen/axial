package axial.runtime;

import java.io.*;
import java.net.URI;
import java.nio.file.*;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.*;
import java.util.function.BiPredicate;
import java.util.stream.Stream;

/**
 * The first reload lists each folder of the packs that cannot change. The table names their files.
 * Without it the first question about a folder of the client finds them. A pack or folder of the
 * player can change, so its listing is never kept.
 */
public final class PackIndex {
    public static Stream<Path> find(Path root, int depth, BiPredicate<Path, BasicFileAttributes> test,
                                    FileVisitOption[] options, Class<?> owner) throws IOException {
        Preparation reload = Preparation.active;
        if (reload == null || depth != Integer.MAX_VALUE || options.length != 0) return Files.find(root, depth, test, options);
        String key = root.toString();
        List<String> pack = reload.pack(root.getFileSystem());
        if (!pack.isEmpty()) {
            String folder = (key.startsWith("/") ? key.substring(1) : key) + "/";
            List<Path> files = new ArrayList<>();
            for (String name : pack) if (name.startsWith(folder)) files.add(root.resolve(name.substring(folder.length())));
            if (!files.isEmpty()) return files.stream();
        }
        if (!pack.isEmpty() || !bundled(root, owner)) return Files.find(root, depth, test, options);
        List<String> known = reload.listing(key);
        if (known != null) return known.stream().map(root::resolve);
        List<Path> paths = new ArrayList<>();
        try (Stream<Path> files = Files.find(root, depth, test, options)) {
            files.forEach(paths::add);
        }
        List<String> names = new ArrayList<>(paths.size());
        for (Path path : paths) names.add(root.relativize(path).toString());
        reload.keep(key, names);
        return paths.stream();
    }

    private static boolean bundled(Path root, Class<?> owner) {
        if (!root.isAbsolute() || !root.startsWith("/assets/minecraft")) return false;
        try {
            URI source = owner.getProtectionDomain().getCodeSource().getLocation().toURI();
            FileSystem fs = root.getFileSystem();
            if (fs.getClass().getName().equals("cpw.mods.niofs.union.UnionFileSystem")) {
                // Only the archive that holds both the game's class and its
                // asset marker. Other packs have their own file system.
                return fs.isReadOnly() && Paths.get(source).getFileSystem() == fs
                    && Paths.get(owner.getResource("/assets/.mcassetsroot").toURI()).getFileSystem() == fs;
            }
            if (!fs.getClass().getName().equals("jdk.nio.zipfs.ZipFileSystem")) return false;
            // The file system is named after its archive, in the same way in every folder.
            return root.toUri().toString().startsWith("jar:file:") && Files.isSameFile(Paths.get(fs.toString()), new File(source).toPath());
        } catch (Exception unavailable) {
            return false;
        }
    }
}
