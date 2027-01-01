package axial;

import java.util.*;

/** Matching reads the original program. Rewriting uses what the match found and doesn't search. */
interface Pass {
    enum Cardinality { ONE, EACH }

    /** All edits to one class. Each pass fixes the order and meaning of its points and symbols. */
    record Site(String owner, List<Program.Point> points, List<Symbol> symbols, Template template) {
        Site(String owner, List<Program.Point> points, List<Symbol> symbols) { this(owner, points, symbols, null); }
    }

    String id();
    Cardinality expects();
    List<Site> match(Program p);
    void rewrite(Site site, Edit e);
}
