package axial.runtime;

import java.nio.ByteBuffer;
import java.nio.file.FileSystem;
import java.util.*;
import java.util.concurrent.CompletableFuture;

/** What the first reload computes once. Everything ends with that reload and nothing outlives the process. */
public final class Preparation {
    static volatile Preparation active;
    private static boolean started;
    private static final boolean PROFILE = Boolean.getBoolean("axial.diagnostics");
    private static final int NAMES = 48000;
    private final Map<String, List<String>> listings = new TreeMap<>();
    private final Map<FileSystem, List<String>> packs = new IdentityHashMap<>();
    final Models.Shared models = new Models.Shared();
    final Quads quads = new Quads();
    final Order order = new Order();
    final Setup setup = new Setup();
    final Map<Object, Shapes.Compared> compared = new IdentityHashMap<>();
    final Map<Object, Object> glyphs = new IdentityHashMap<>();
    private Shaders shaders;
    private int names, hits;

    /** The names of all files in a pack that the table knows. */
    synchronized List<String> pack(FileSystem files) {
        return packs.computeIfAbsent(files, own -> {
            ByteBuffer pack = Contents.pack(own);
            if (pack == null) return Collections.emptyList();
            Found.text(pack);
            return Arrays.asList(Found.text(pack).split("\n"));
        });
    }

    synchronized List<String> listing(String root) {
        List<String> known = listings.get(root);
        if (known != null) hits++;
        return known;
    }

    synchronized void keep(String root, List<String> found) {
        if (found.size() <= NAMES - names && listings.putIfAbsent(root, found) == null) names += found.size();
    }

    /** Shaders belong to one source. The preloaded interface and the reload each have their own. */
    synchronized Shaders shaders(Object compiler, Object source, Object device) {
        if (shaders == null || !shaders.serves(compiler, source, device)) shaders = new Shaders(compiler, source, device);
        return shaders;
    }

    private synchronized String report() {
        return "listings=" + hits + "/" + listings.size() + " predicates=" + models.hits()
            + " shaders=" + (shaders == null ? 0 : shaders.hits());
    }

    /** The entry point starts this and so does the reload, because either can be missing. */
    public static synchronized void start() {
        if (started) return;
        started = true;
        active = new Preparation();
    }

    public static void finishWith(CompletableFuture<?> reload) {
        Preparation first = active;
        if (first == null) return;
        reload.whenComplete((v, failure) -> {
            if (active != first) return;
            active = null;
            if (PROFILE) System.err.println("Axial reload reuse " + first.report());
        });
    }
}
