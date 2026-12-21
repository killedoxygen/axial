package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static org.objectweb.asm.Opcodes.*;

/** The first resource reload: the call that starts it, the method that runs it and its instance. */
record Reload(Program.Point start, Names.Symbol run, Names.Symbol done) {
    static final String FUTURE = "Ljava/util/concurrent/CompletableFuture;";
    private static final String EXECUTOR = "Ljava/util/concurrent/Executor;";

    /** Every recipe exchange ends with the reload that it serves. */
    static final Pass EXCHANGE = new Edges("preparation_cache", Pass.Cardinality.ONE, p -> {
        var reload = find(p);
        var run = p.method(reload.run);
        var points = new ArrayList<>(List.of(new Program.Point(reload.run.owner(), run, Flow.entry(run))));
        for (var node : run.instructions) if (node.getOpcode() == ARETURN) points.add(new Program.Point(reload.run.owner(), run, node));
        return List.of(new Pass.Site(reload.run.owner(), points, List.of(reload.done)));
    }, (site, e) -> {
        e.before(site.points().get(0), Edit.helper("Preparation", "start", "()V"));
        for (var end : site.points().subList(1, site.points().size()))
            e.before(end, new InsnNode(DUP), e.call(site.symbols().get(0)), Edit.helper("Preparation", "finishWith", "(" + FUTURE + ")V"));
    });

    static Reload find(Program p) { return p.role(Reload.class, Reload::match); }

    String game() { return start.owner(); }
    String instance() { return done.owner(); }

    // Later reloads answer with a future. Only the game itself starts one without a result.
    private static Reload match(Program p) {
        var facts = p.facts();
        var starts = new ArrayList<Program.Point>();
        for (var factory : facts.declared("(" + EXECUTOR.repeat(2) + FUTURE))
            if (Type.getReturnType(factory.descriptor()).getSort() == Type.OBJECT)
                for (var call : facts.calls(factory.owner(), factory.name(), factory.descriptor()))
                    if (call.method().desc.endsWith(")V")) starts.add(call);
        var start = unique(starts, call -> true, "reload");
        var call = (MethodInsnNode) start.at();
        String owner = call.owner;
        if (p.type(owner).isInterface()) owner = unique(facts.implementors(owner),
            type -> p.declares(type, call.name, call.desc), "reload");
        String instance = Type.getReturnType(call.desc).getInternalName();
        var done = unique(p.code(instance).methods, m -> m.desc.equals("()" + FUTURE), "reload");
        return new Reload(start, new Names.Symbol(owner, call.name, call.desc), new Names.Symbol(instance, done.name, done.desc));
    }
}
