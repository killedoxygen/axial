package axial.runtime;

import java.io.IOException;
import java.net.URI;
import java.nio.file.*;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.*;
import java.util.function.BiPredicate;
import java.util.stream.Stream;

/** Only the immutable client archive is indexed. Never keep the listing of a user pack or directory. */
public final class PackIndex {
    public static Stream<Path> find(Path root, int depth, BiPredicate<Path, BasicFileAttributes> test,
                                    FileVisitOption[] options, Class<?> owner) throws IOException {
        Preparation reload = Preparation.active;
        if (reload == null || depth != Integer.MAX_VALUE || options.length != 0 || !bundled(root, owner))
            return Files.find(root, depth, test, options);
        String key = root.toString();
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

    static boolean valid(String name) {
        return !name.isEmpty() && name.length() <= 512 && name.charAt(0) != '/'
            && !name.contains("..") && name.indexOf('\\') < 0 && name.indexOf(':') < 0;
    }

    private static boolean bundled(Path root, Class<?> owner) {
        if (!root.isAbsolute() || !root.startsWith("/assets/minecraft")) return false;
        try {
            URI source = owner.getProtectionDomain().getCodeSource().getLocation().toURI();
            FileSystem fs = root.getFileSystem();
            if (fs.getClass().getName().equals("cpw.mods.niofs.union.UnionFileSystem")) {
                // Both the game class and its built-in asset marker must belong
                // to this exact read-only mount. Other packs get their own FS.
                return fs.isReadOnly() && Paths.get(source).getFileSystem() == fs
                    && Paths.get(owner.getResource("/assets/.mcassetsroot").toURI()).getFileSystem() == fs;
            }
            if (!fs.getClass().getName().equals("jdk.nio.zipfs.ZipFileSystem")) return false;
            String jar = root.toUri().getRawSchemeSpecificPart();
            return Paths.get(URI.create(jar.substring(0, jar.indexOf("!/")))).equals(Paths.get(source));
        } catch (Exception unavailable) {
            return false;
        }
    }
}
