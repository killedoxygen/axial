package axial;

import java.util.*;

/** Matching reads the pristine program. Rewriting applies the evidence it found and never searches. */
interface Pass {
    enum Cardinality { ONE, EACH }

    /** Every class whose code decided that an edit is safe. A loader has to find all of them as they were. */
    record Proof(String id, Set<String> types) {}

    /** All edits to one class. Each pass fixes the order and meaning of its points and symbols. */
    record Site(String owner, List<Program.Point> points, List<Names.Symbol> symbols, Template template, Proof proof) {
        Site(String owner, List<Program.Point> points, List<Names.Symbol> symbols, Template template) { this(owner, points, symbols, template, null); }
        Site(String owner, List<Program.Point> points, List<Names.Symbol> symbols) { this(owner, points, symbols, null, null); }
    }

    String id();
    Cardinality expects();
    List<Site> match(Program p);
    void rewrite(Site site, Edit e);
}
