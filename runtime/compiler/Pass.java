package axial;

import java.util.List;

/** Matching reads the pristine program. Rewriting applies the evidence it found and never searches. */
interface Pass {
    enum Cardinality { ONE, EACH }

    /** All edits to one class. Each pass fixes the order and meaning of its points and symbols. */
    record Site(String owner, List<Program.Point> points, List<Names.Symbol> symbols, Template template) {
        Site(String owner, List<Program.Point> points, List<Names.Symbol> symbols) { this(owner, points, symbols, null); }
    }

    String id();
    Cardinality expects();
    List<Site> match(Program p);
    void rewrite(Site site, Edit e);
}
