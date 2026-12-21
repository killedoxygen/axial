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
            var sites = pass.match(c.program);
            if (sites.isEmpty()) throw new Refused(Reason.MISSING, pass.id());
            if (pass.expects() == Pass.Cardinality.ONE && sites.size() != 1) throw new Refused(Reason.AMBIGUOUS, pass.id());
            for (var site : sites) pass.rewrite(site, c.edit(site));
            return "edge";
        });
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
        new Family("entry_bootstrap", List.of(), Families::entry),
        new Family("state_geometry", List.of(), Geometry::cache),
        new Family("wall_geometry", List.of("entry_bootstrap"), Geometry::walls),
        new Family("center_support", List.of("entry_bootstrap"), c -> Geometry.support(c, "$2")),
        new Family("rigid_support", List.of("entry_bootstrap"), c -> Geometry.support(c, "$3")),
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

    private static String entry(Contracts c) {
        String main = CLIENT + "main/Main", boot = MC + "server/Bootstrap";
        c.hierarchy(main, "java/lang/Object");
        var bootstrap = c.method(boot, "bootStrap", PUBLIC | STATIC, "()V");
        var entry = c.method(main, "main", PUBLIC | STATIC, "([Ljava/lang/String;)V");
        if (!c.callsDirectlyOrViaLambda(main, entry, boot, bootstrap)) {
            if (c.declares(main, "run", "([Ljava/lang/String;Z)V")) {
                var helper = c.method(main, "run", PUBLIC | STATIC, "([Ljava/lang/String;Z)V");
                c.calls(main, entry, main, helper);
                entry = helper;
            } else {
                main = CLIENT + "Minecraft";
                entry = c.method(main, "<init>", PUBLIC, "(L" + CLIENT + "main/GameConfig;)V");
            }
            c.calls(main, entry, boot, bootstrap);
        }
        var owner = c.replace(main);
        var body = Resources.method(owner, entry);
        int calls = 0;
        for (var method : owner.methods) {
            if (method != body && (method.access & ACC_SYNTHETIC) == 0) continue;
            for (var node : method.instructions.toArray()) {
                if (node instanceof MethodInsnNode call && call.owner.equals(c.names.type(boot))
                        && call.name.equals(bootstrap.name()) && call.desc.equals(bootstrap.descriptor())
                        && call.getOpcode() == INVOKESTATIC) {
                    Edit.wrap(method.instructions, call, "Geometry", "bootstrap");
                    calls++;
                }
            }
        }
        Resources.expect(calls == 1, main);
        var code = body.instructions;
        var report = "net/minecraft/CrashReport";
        var preload = c.names.symbol(report, "preload", "()V");
        for (var node : code.toArray()) {
            if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC
                    || !call.owner.equals(c.names.type(report)) || !call.name.equals(preload.name())
                    || !call.desc.equals("()V")) continue;
            c.method(report, "preload", PUBLIC | STATIC, "()V");
            var warm = List.of(LEVEL + "block/Blocks", MC + "world/item/Items", LEVEL + "block/Block",
                LEVEL + "block/state/StateDefinition", MC + "world/entity/EntityType").stream()
                    .map(c.names::type).filter(n -> c.inputs.definition(n) != null)
                    .map(n -> n.replace('/', '.')).toList();
            code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKESTATIC, call.owner, call.name, call.desc, false)));
            code.insertBefore(call, new LdcInsnNode(String.join(",", warm)));
            code.set(call, Resources.helper("Startup", "preload", "(" + Resources.HANDLE + "Ljava/lang/String;)V"));
        }
        String nativeBoot = "com/mojang/blaze3d/platform/NativeLibrariesBootstrap";
        if (c.inputs.definition(nativeBoot) == null) return "registry";
        var load = c.method(nativeBoot, "loadLibraries", PUBLIC | STATIC, "()V");
        c.calls(main, entry, nativeBoot, load);
        String types = UTIL + "datafix/DataFixTypes";
        var field = c.field(types, "TYPES_FOR_LEVEL_LIST", PUBLIC | STATIC | ACC_FINAL, "Ljava/util/Set;");
        c.reads(main, entry, types, field);
        String fixers = UTIL + "datafix/DataFixers";
        c.calls(main, entry, fixers, c.method(fixers, "optimize", PUBLIC | STATIC, "(Ljava/util/Set;)Ljava/util/concurrent/CompletableFuture;"));
        int stage = 0;
        for (var node : code.toArray()) {
            if (node instanceof MethodInsnNode call && call.owner.equals(nativeBoot)
                    && call.name.equals(load.name()) && call.desc.equals(load.descriptor())) {
                Resources.expect(stage++ == 0, main);
                code.insertBefore(call, new LdcInsnNode(new Handle(
                    H_INVOKESTATIC, call.owner, call.name, call.desc, false)));
                code.set(call, Resources.helper("Startup", "load", "(" + Resources.HANDLE + ")V"));
            }
            if (node instanceof FieldInsnNode f && f.owner.equals(types) && f.name.equals(field.name())) {
                Resources.expect(stage++ == 1, main);
                code.insertBefore(f, Resources.helper("Startup", "check", "()V"));
            }
        }
        Resources.expect(stage == 2, main);
        return "native_overlap";
    }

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
