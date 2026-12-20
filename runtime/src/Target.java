package axial;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;

/** One row per verified release. Missing entries mean that hook isn't applicable. */
final class Target {
    enum Hook {
        REGISTRY, NEIGHBORS, WALL, ENTRY, LOAD, CLIENT, GEOMETRY, TRANSITIONS, FACE_TEST,
        TITLE, PAUSE, OVERLAY, MIPMAP, RESOURCE, FONT, UNIHEX, TEXTURE, BAKERY, SELECTOR,
        ROOTS, PARENTS, QUADS, PACK, FACES
    }

    static final class Patch {
        final Hook hook;
        final String digest;

        Patch(Hook hook, String digest) {
            this.hook = hook;
            this.digest = digest;
        }
    }

    static final class Screen {
        final String family, render, graphics, owner, fill, text, font, fontField, visible;
        final boolean classic, cursor;

        Screen(String[] names) {
            family = names[0];
            classic = family.equals("classic");
            cursor = family.equals("cursor");
            render = names[1];
            graphics = names[2];
            owner = names[3];
            fill = names[4];
            text = names[5];
            font = names[6];
            fontField = names[7];
            visible = names.length > 8 ? names[8] : null;
        }

        String adapter() {
            return "axial.Draw_" + family.replace('-', '_') + "_" + owner.replace('/', '_');
        }

        String descriptor() {
            if (classic) return "(IIF)V";
            return "(L" + graphics + (cursor ? ";)V" : ";IIF)V");
        }
    }

    static final class Geometry {
        final String init, cache, suffix, instance, zero, offset, collision, support;
        final String world, position, shape;

        Geometry(String[] fields, boolean named) {
            init = named ? "initCache" : "a";
            suffix = named ? "$Cache" : "$a";
            cache = named ? "cache" : "B";
            instance = named ? "INSTANCE" : "a";
            zero = named ? "ZERO" : "c";
            offset = named ? "hasOffsetFunction" : "u";
            collision = named ? "getCollisionShape" : "g";
            support = named ? "getBlockSupportShape" : "h";
            world = named ? "net/minecraft/world/level/EmptyBlockGetter" : fields[4];
            position = named ? "net/minecraft/core/BlockPos" : fields[5];
            String getter = named ? "net/minecraft/world/level/BlockGetter" : fields[6];
            String voxel = named ? "net/minecraft/world/phys/shapes/VoxelShape" : fields[7];
            shape = "(L" + getter + ";L" + position + ";)L" + voxel + ";";
        }
    }

    final Map<String, Patch> classes = new HashMap<>();
    final Screen screen;
    final Fonts fonts;
    final Geometry geometry;
    final Gameplay.Binding gameplay;

    final boolean wrapper, named;
    final int titleReturns;
    final String version, java, fadeIn, shapes, bootstrap, join;

    static Target select(String version, int java) throws IOException {
        String prefix = version + "\t" + java + "\t";
        try (BufferedReader rows = new BufferedReader(new InputStreamReader(
                Target.class.getResourceAsStream("releases.tsv"), StandardCharsets.US_ASCII))) {
            for (String line; (line = rows.readLine()) != null;) {
                if (line.startsWith(prefix)) return new Target(line.split("\t"));
            }
        }
        return null;
    }

    private Target(String[] row) {
        version = row[0];
        java = row[1];
        wrapper = row[3].equals("net.minecraft.launchwrapper.Launch");
        screen = new Screen(row[5].split(","));
        String[] title = row[6].split(",");
        add(title[0], Hook.TITLE);
        titleReturns = Integer.parseInt(title[1]);
        add(row[7], Hook.PAUSE);
        String[] overlay = row[8].split(",");
        add(overlay[0], Hook.OVERLAY);
        fadeIn = overlay.length > 1 ? overlay[1] : null;
        named = version.startsWith("26.");
        addGroup(row[9], Hook.REGISTRY, named ? Hook.TRANSITIONS : Hook.NEIGHBORS, Hook.WALL, Hook.ENTRY, Hook.LOAD);
        String[] support = row[10].split(",");
        geometry = support.length > 3 ? new Geometry(support, named) : null;
        if (geometry != null) add(support[3], Hook.GEOMETRY);
        shapes = support.length >= 3 ? support[2] : null;
        if (shapes != null) {
            add(support[0], Hook.FACE_TEST);
            add(support[1], Hook.FACE_TEST);
        }
        bootstrap = named ? "bootStrap" : "a";
        join = named ? "joinIsNotEmpty" : "c";
        add(row[11], Hook.MIPMAP);
        add(row[12], Hook.RESOURCE);
        String[] providers = row[13].split(",");
        add(providers[0], Hook.FONT);
        if (providers.length > 1) providers[4] = add(providers[4], Hook.UNIHEX);
        fonts = providers.length == 1 ? null : new Fonts(providers);
        add(row[14], Hook.TEXTURE);
        addGroup(row[15], Hook.BAKERY, Hook.SELECTOR);
        addGroup(row[16], Hook.ROOTS, Hook.PARENTS, Hook.QUADS);
        addGroup(row[18], Hook.PACK, Hook.FACES);
        String[] client = row[17].split(",");
        add(client[0], Hook.CLIENT);
        gameplay = client.length == 1 ? null : new Gameplay.Binding(client);
    }

    private void addGroup(String entry, Hook... hooks) {
        if (entry.equals("-")) return;
        String[] classes = entry.split(",");
        for (int i = 0; i < classes.length; i++) add(classes[i], hooks[i]);
    }

    private String add(String entry, Hook hook) {
        if (entry.equals("-")) return null;
        int split = entry.indexOf(':');
        String name = entry.substring(0, split);
        classes.put(name, new Patch(hook, entry.substring(split + 1)));
        return name;
    }
}
