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
        REGISTRY, WALL, ENTRY, LOAD, FACE_TEST, TITLE, PAUSE, OVERLAY, MIPMAP, RESOURCE, FONT, UNIHEX, TEXTURE,
        BAKERY, SELECTOR, ROOTS, PARENTS, QUADS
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
        final String render, graphics, owner, fill, text, font, fontField, visible;
        final boolean classic, pose, cursor;

        Screen(String[] names) {
            classic = names[0].equals("classic");
            pose = names[0].equals("pose");
            cursor = names[0].equals("cursor");
            render = names[1];
            graphics = names[2];
            owner = names[3];
            fill = names[4];
            text = names[5];
            font = names[6];
            fontField = names[7];
            visible = names.length > 8 ? names[8] : null;
        }

        String descriptor() {
            if (classic) return "(IIF)V";
            return "(L" + graphics + (cursor ? ";)V" : ";IIF)V");
        }
    }

    final Map<String, Patch> classes = new HashMap<>();
    final Screen screen;
    final Fonts fonts;
    final boolean wrapper;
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
        addGroup(row[9], Hook.REGISTRY, Hook.WALL, Hook.ENTRY, Hook.LOAD);
        String[] support = row[10].split(",");
        shapes = support.length == 3 ? support[2] : null;
        if (shapes != null) {
            add(support[0], Hook.FACE_TEST);
            add(support[1], Hook.FACE_TEST);
        }
        boolean named = version.startsWith("26.");
        bootstrap = named ? "bootStrap" : "a";
        join = named ? "joinIsNotEmpty" : "c";
        add(row[11], Hook.MIPMAP);
        add(row[12], Hook.RESOURCE);
        String[] providers = row[13].split(",");
        add(providers[0], Hook.FONT);
        if (providers.length > 1) providers[4] = add(providers[4], Hook.UNIHEX);
        fonts = providers.length == 1 ? null : new Fonts(providers, named);
        add(row[14], Hook.TEXTURE);
        addGroup(row[15], Hook.BAKERY, Hook.SELECTOR);
        addGroup(row[16], Hook.ROOTS, Hook.PARENTS, Hook.QUADS);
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
