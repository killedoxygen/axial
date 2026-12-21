package axial;

import java.util.*;
import java.util.function.*;
import org.objectweb.asm.Handle;
import org.objectweb.asm.tree.*;
import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** Structural choices describe APIs, never a release number or a loader brand. */
final class Families {
    private static final String MC = "net/minecraft/";
    private static final String LEVEL = MC + "world/level/";
    private static final String CHUNK = LEVEL + "chunk/";
    private static final String CLIENT = MC + "client/";
    private static final String UTIL = MC + "util/";
    private static final String OBJECT = "Ljava/lang/Object;";
    private static final String CODEC = "Lcom/mojang/serialization/Codec;";
    private static final int PUBLIC = ACC_PUBLIC, STATIC = ACC_STATIC;

    record Family(String id, List<String> requires, Function<Contracts, String> resolver) {}

    private static Family edge(Pass pass, String... requires) {
        return new Family(pass.id(), List.of(requires), c -> {
            require(pass, c);
            return "edge";
        });
    }

    /** Passes that share a class. The first one names the capability and the others are optional. */
    private static Family shared(Pass first, Pass... others) {
        return new Family(first.id(), List.of(), c -> {
            require(first, c);
            var applied = new ArrayList<>(List.of("edge"));
            for (var pass : others) if (apply(pass, c)) applied.add(pass.id());
            return String.join("_", applied);
        });
    }

    private static void require(Pass pass, Contracts c) {
        if (!apply(pass, c)) throw new Refused(Reason.MISSING, pass.id());
    }

    private static boolean apply(Pass pass, Contracts c) {
        var sites = pass.match(c.program);
        if (pass.expects() == Pass.Cardinality.ONE && sites.size() > 1) throw new Refused(Reason.AMBIGUOUS, pass.id());
        for (var site : sites) pass.rewrite(site, c.edit(site));
        return !sites.isEmpty();
    }

    // A client without names supplies the same contract through structural roles.
    private static Family named(String id, BiConsumer<Program, Names> roles, Function<Contracts, String> contract,
                                String... requires) {
        return new Family(id, List.of(requires), c -> {
            if (!c.inputs.labelled) roles.accept(c.program, c.names);
            return contract.apply(c);
        });
    }

    /** Every client resolves this one list. Edits anchored on library calls never read a game name. */
    static final List<Family> ALL = List.of(
        edge(Edges.LAZY_DFU),
        edge(Speech.DEVICE),
        edge(Speech.SCREEN, "speech"),
        edge(Edges.ARCHIVE_INDEX),
        edge(Edges.TEXTURE_IO),
        edge(Edges.MIPMAP_GAMMA),
        edge(Edges.AUDIO_INIT),
        shared(Startup.DEFINITIONS, Startup.REGISTRIES, Startup.LIBRARIES),
        new Family("state_geometry", List.of(), Geometry::cache),
        new Family("wall_geometry", List.of("startup"), Geometry::walls),
        new Family("center_support", List.of("startup"), c -> Geometry.support(c, "$2")),
        new Family("rigid_support", List.of("startup"), c -> Geometry.support(c, "$3")),
        new Family("initial_reload", List.of(), InitialReload::resolve),
        named("splash_exit", Roles::splash, Presentation::splash),
        new Family("initial_title", List.of("splash_exit"), Presentation::title),
        new Family("state_construction", List.of(), StateLink::resolve),
        named("preparation_cache", Roles::reload, Recipes::reload),
        new Family("pack_paths", List.of(), Recipes::paths),
        new Family("resource_readers", List.of(), Resources::reader),
        new Family("texture_pixels", List.of(), Resources::textures),
        new Family("cutout_coverage", List.of(), Resources::cutout),
        new Family("shader_stages", List.of("preparation_cache"), Resources::stages),
        new Family("glyph_warmup", List.of(), Resources::fonts),
        new Family("unihex", List.of(), Resources::glyphs),
        new Family("model_recipes", List.of("resource_readers", "pack_paths", "preparation_cache"), Recipes::models),
        named("multipart_predicates", Roles::multipart, Models::multipart, "preparation_cache"),
        new Family("face_winding", List.of("preparation_cache"), Recipes::winding),
        new Family("model_roots", List.of(), Models::roots),
        new Family("parent_chains", List.of(), Models::parents),
        new Family("culled_faces", List.of(), Models::faces),
        new Family("palette_storage", List.of(), Families::palettes)
    );

    static String ref(String name) { return "L" + name + ";"; }

    private static String palettes(Contracts c) {
        String container = CHUNK + "PalettedContainer", readOnly = CHUNK + "PalettedContainerRO";
        String palette = CHUNK + "Palette", storage = UTIL + "BitStorage";
        String id = ref(MC + "core/IdMap"), buffer = ref(MC + "network/FriendlyByteBuf");
        c.owner(container);
        c.hierarchy(container, "java/lang/Object", CHUNK + "PaletteResize", readOnly);
        var strategy = c.field(container, "strategy", ACC_PRIVATE | ACC_FINAL,
            ref(CHUNK + "Strategy"), ref(container + "$Strategy"));
        boolean separate = strategy.descriptor().equals(c.names.descriptor(ref(CHUNK + "Strategy")));
        String layout = separate ? CHUNK + "Strategy" : container + "$Strategy";
        c.method(layout, "getIndex", PUBLIC, "(III)I");
        var data = c.field(container, "data", ACC_PRIVATE | ACC_VOLATILE, ref(container + "$Data"));
        var get = c.method(container, "get", ACC_PROTECTED, "(I)" + OBJECT);
        c.reads(container, get, container, data);
        c.implementation(container, readOnly, "get", PUBLIC, "(III)" + OBJECT);
        c.method(container, "set", PUBLIC, "(III" + OBJECT + ")V");
        c.method(container, "getAndSet", PUBLIC, "(III" + OBJECT + ")" + OBJECT);
        c.method(container, "getAndSetUnchecked", PUBLIC, "(III" + OBJECT + ")" + OBJECT);
        c.method(container, "copy", PUBLIC, "()" + ref(container));
        c.implementation(container, readOnly, "recreate", PUBLIC, "()" + ref(container));
        c.method(container, "read", PUBLIC, "(" + buffer + ")V");
        c.implementation(container, readOnly, "write", PUBLIC, "(" + buffer + ")V");
        String params = (separate ? "" : id) + ref(layout);
        String packed = ref(readOnly + "$PackedData");
        c.type(readOnly + "$PackedData");
        c.implementation(container, readOnly, "pack", PUBLIC, "(" + params + ")" + packed);
        c.method(container, "unpack", (separate ? PUBLIC : ACC_PRIVATE) | STATIC,
            "(" + params + packed + ")Lcom/mojang/serialization/DataResult;");
        for (String codec : List.of("codecRO", "codecRW"))
            c.method(container, codec, PUBLIC | STATIC, "(" + (separate ? "" : id) + CODEC + ref(layout) + OBJECT + ")" + CODEC);
        for (String kind : List.of("SingleValuePalette", "LinearPalette", "HashMapPalette", "GlobalPalette")) {
            c.hierarchy(CHUNK + kind, "java/lang/Object", palette);
            c.implementation(CHUNK + kind, palette, "valueFor", PUBLIC, "(I)" + OBJECT);
            c.implementation(CHUNK + kind, palette, "idFor", PUBLIC,
                "(" + OBJECT + (separate ? ref(CHUNK + "PaletteResize") : "") + ")I");
        }
        for (String kind : List.of("SimpleBitStorage", "ZeroBitStorage")) {
            c.hierarchy(UTIL + kind, "java/lang/Object", storage);
            c.implementation(UTIL + kind, storage, "get", PUBLIC, "(I)I");
            c.implementation(UTIL + kind, storage, "set", PUBLIC, "(II)V");
            c.implementation(UTIL + kind, storage, "unpack", PUBLIC, "([I)V");
        }
        new Methods(c, container)
            .type("Strategy", layout)
            .type("Data", container + "$Data")
            .type("CountConsumer", container + "$CountConsumer")
            .type("Packed", readOnly + "$PackedData")
            .type("IdMap", MC + "core/IdMap")
            .types(UTIL, "BitStorage", "SimpleBitStorage", "ZeroBitStorage")
            .types(CHUNK, "Palette", "PaletteResize", "SingleValuePalette", "LinearPalette", "HashMapPalette", "Configuration")
            .declared("SimpleBitStorage", "getRaw", storage)
            .declared("HashMapPalette", "idFor", palette)
            .declared("HashMapPalette", "getSize", palette)
            .declared("Storage", "getAll", readOnly)
            .declared("Storage", "count", readOnly)
            .declared("Storage", "pack", readOnly)
            .bind("Storage", separate ? "strategy" : "registry");
        return separate ? "standalone_strategy" : "registry_strategy";
    }
}
