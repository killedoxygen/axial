package axial.link;

import java.io.IOException;
import java.util.*;
import net.neoforged.fml.loading.FMLLoader;
import net.neoforged.fml.loading.moddiscovery.ModFile;
import net.neoforged.neoforgespi.transformation.*;
import org.objectweb.asm.Type;

/** NeoForge without ModLauncher. There every transformer tells which classes it wants. */
public final class Processor implements ClassProcessor {
    private final Guard guard;
    private Collection<ClassProcessor> all = List.of();
    private boolean checked;

    public Processor() {
        Guard loaded;
        try { loaded = new Guard(); }
        catch (IOException | RuntimeException unavailable) { loaded = null; }
        guard = loaded;
    }

    public ProcessorName name() { return new ProcessorName("axial", "runtime"); }
    public Set<ProcessorName> runsAfter() { return Set.of(ClassProcessorIds.COMPUTING_FRAMES, ClassProcessorIds.MIXIN); }
    public OrderingHint orderingHint() { return OrderingHint.LATE; }
    public void link(LinkContext context) { all = context.processors().values(); }

    public boolean handlesClass(SelectionContext context) {
        return guard != null && !context.empty() && guard.owns(context.type().getInternalName());
    }

    public ComputeFlags processClass(TransformationContext context) {
        checkTransforms();
        return guard.apply(context.node()) ? ComputeFlags.COMPUTE_FRAMES : ComputeFlags.NO_REWRITE;
    }

    private synchronized void checkTransforms() {
        if (checked) return;
        checked = true;
        try {
            for (var file : FMLLoader.getCurrent().getLoadingModList().getAllModFiles())
                for (String path : ((ModFile) file).getAccessTransformers()) guard.access(file.getContents().openFile(path), false);
            boolean late = false;
            for (var other : all) {
                // A later one could ask for a class that nobody defines, and would then see an edit that no other class does.
                if (late) guard.reject("late-transformer");
                else if (other == this) late = true;
                else if (other.getClass().getClassLoader() != ClassProcessor.class.getClassLoader())
                    guard.transformer(name -> other.handlesClass(new SelectionContext(Type.getObjectType(name), false)));
            }
            if (!late) guard.reject("unverified-order");
        } catch (Exception | LinkageError unavailable) {
            guard.reject("unverified-" + unavailable.getClass().getSimpleName());
        }
    }
}
