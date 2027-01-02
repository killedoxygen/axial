package axial;

import java.util.*;
import java.util.function.Supplier;

import static axial.Contracts.*;

/** The list for every client. No entry knows a release number, a game name or a loader. */
final class Families {
    /** One capability. At least one pass must apply. All of them can edit the same classes. */
    record Family(String id, List<String> requires, List<Pass> passes) {
        /** A pass that meets the change of a mod leaves its part to the game. The others still apply. */
        String edit(Contracts contracts, Supplier<Contracts> trial) {
            var applied = new ArrayList<String>();
            Refused refusal = null;
            for (var pass : passes) {
                var sites = pass.match(contracts.program);
                if (pass.expects() == Pass.Cardinality.ONE && sites.size() > 1) throw new Refused(Reason.AMBIGUOUS, pass.id());
                if (sites.isEmpty()) continue;
                try {
                    var alone = trial.get();
                    for (var site : sites) pass.rewrite(site, alone.edit(site));
                    alone.undisturbed();
                } catch (Refused disturbed) {
                    if (disturbed.reason.code() != Reason.OWNERSHIP_CONFLICT) throw disturbed;
                    refusal = disturbed;
                    continue;
                }
                for (var site : sites) pass.rewrite(site, contracts.edit(site));
                applied.add(pass.id());
            }
            if (applied.isEmpty()) throw refusal != null ? refusal : new Refused(Reason.MISSING, id);
            contracts.joined();
            return String.join(" ", applied);
        }
    }

    private static Family edge(Pass pass, String... requires) { return new Family(pass.id(), List.of(requires), List.of(pass)); }

    private static Family shared(Pass... passes) { return new Family(passes[0].id(), List.of(), List.of(passes)); }

    static final List<Family> ALL = List.of(
        edge(Fixers.RULES),
        edge(Speech.DEVICE),
        edge(Speech.SCREEN, "speech"),
        edge(Edges.ARCHIVE_INDEX),
        edge(Edges.ASSET_LOOKUP),
        shared(Edges.TEXTURE_IO, Edges.MIPMAP_GAMMA),
        edge(Edges.AUDIO_INIT),
        edge(Sound.START),
        edge(Atlas.UPLOAD),
        edge(Atlas.SLOTS),
        shared(Startup.DEFINITIONS, Startup.NATIVES, Startup.BRIDGE, Startup.REGISTRIES, Startup.REPORT, Startup.ACCOUNT,
            Fixers.TYPES, Fixers.CLIENT, Startup.IDLE),
        edge(Startup.PROCESSOR),
        edge(Geometry.SHAPES),
        edge(Geometry.WALLS, "startup"),
        edge(Presentation.SPLASH),
        edge(Presentation.TITLE, "splash_exit"),
        shared(StateLink.CONSTRUCTION, StateLink.TRANSITIONS),
        edge(Reload.LIFETIME),
        edge(Reload.ORDER, "first_reload"),
        edge(Reload.FRAMES, "first_reload"),
        edge(Reload.ALONE, "model_priority"),
        edge(Edges.PACK_LISTING, "first_reload"),
        edge(Edges.PACK_READS),
        edge(Edges.CUTOUT_COVERAGE),
        edge(Edges.SHADER_STAGES, "first_reload"),
        edge(Glyphs.WARMUP),
        edge(Glyphs.DIGITS),
        edge(Glyphs.PAGES),
        new Family("model_roots", List.of("first_reload"), List.of(Models.ROOTS, Models.CONDITIONS, Models.PARTS, Models.DEPENDENCIES,
            Models.MATERIALS, Models.TURNED, Models.LOCATIONS, Models.VARIANTS, Models.COLOURS,
            Quads.FACES, Quads.AREAS, Quads.MODELS, Quads.MISSES, Reload.IMAGES)),
        edge(Models.PARENTS),
        edge(Palettes.PACK),
        edge(Climate.CORNERS),
        edge(Colour.BLEND),
        edge(Springs.NEAREST),
        edge(Climate.NOISES),
        edge(Climate.TURNS, "climate_noises")
    );

    /** The same with a loader, where mods can rely on the order in which the game loads. */
    static final List<Family> LOADED = ALL.stream().filter(family -> !family.id().equals("reload_barrier"))
        .map(family -> family.id().equals("model_priority") ? edge(Reload.MODS, "first_reload") : family).toList();
}
