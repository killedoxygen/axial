package axial;

import java.util.*;

import static axial.Contracts.*;

/** Every client resolves this one list. No entry knows a release number, a game name or a loader. */
final class Families {
    /** One capability. The first pass must apply. The others edit the same classes where they can. */
    record Family(String id, List<String> requires, List<Pass> passes) {
        String edit(Contracts contracts) {
            var applied = new ArrayList<String>();
            for (var pass : passes) {
                var sites = pass.match(contracts.program);
                if (pass.expects() == Pass.Cardinality.ONE && sites.size() > 1) throw new Refused(Reason.AMBIGUOUS, pass.id());
                if (sites.isEmpty() && pass == passes.get(0)) throw new Refused(Reason.MISSING, pass.id());
                for (var site : sites) pass.rewrite(site, contracts.edit(site));
                if (!sites.isEmpty()) applied.add(pass.id());
            }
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
        edge(Atlas.UPLOAD),
        shared(Startup.DEFINITIONS, Startup.NATIVES, Startup.BRIDGE, Startup.REGISTRIES, Startup.REPORT, Startup.ACCOUNT,
            Fixers.TYPES, Fixers.CLIENT, Startup.IDLE),
        edge(Geometry.STATES),
        edge(Geometry.WALLS, "startup"),
        edge(Geometry.FACES, "startup"),
        edge(Presentation.SPLASH),
        edge(Presentation.TITLE, "splash_exit"),
        shared(StateLink.CONSTRUCTION, StateLink.TRANSITIONS),
        edge(Reload.LIFETIME),
        edge(Edges.PACK_LISTING, "first_reload"),
        edge(Edges.CUTOUT_COVERAGE),
        edge(Edges.SHADER_STAGES, "first_reload"),
        edge(Glyphs.WARMUP),
        edge(Glyphs.DIGITS),
        edge(Models.CONDITIONS, "first_reload"),
        edge(Models.ROOTS),
        edge(Models.PARENTS),
        edge(Palettes.PACK)
    );
}
