package axial.link;

import java.io.*;
import java.nio.file.Path;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.ClassNode;
import org.spongepowered.asm.mixin.extensibility.*;

public final class Knot implements IMixinConfigPlugin {
    private Guard guard;

    public void onLoad(String name) {
        try { guard = new Guard(); }
        catch (IOException | RuntimeException unavailable) { guard = null; }
    }

    public String getRefMapperConfig() { return null; }
    public List<String> getMixins() { return Collections.emptyList(); }
    public boolean shouldApplyMixin(String target, String mixin) {
        return guard != null && guard.owns(target.replace('.', '/'));
    }

    public void acceptTargets(Set<String> own, Set<String> others) {
        if (guard != null) guard.mixins(others);
    }

    public void preApply(String name, ClassNode node, String mixin, IMixinInfo info) {
        checkAccess();
    }

    private boolean checked;

    private synchronized void checkAccess() {
        if (checked) return;
        checked = true;
        try {
            if (guard.backend.equals("fabric")) {
                Class<?> api = Class.forName("net.fabricmc.loader.impl.FabricLoaderImpl");
                Object tweaker = api.getMethod("getClassTweaker").invoke(api.getField("INSTANCE").get(null));
                Class<?> type = Class.forName("net.fabricmc.loader.impl.lib.classtweaker.api.ClassTweaker");
                java.lang.reflect.Method visitor = type.getMethod("createClassVisitor", int.class, ClassVisitor.class, java.util.function.BiConsumer.class);
                guard.widen((Set<?>) type.getMethod("getTargets").invoke(tweaker), output -> {
                    try {
                        return (ClassVisitor) visitor.invoke(tweaker, Opcodes.ASM9, output,
                            (java.util.function.BiConsumer<String, byte[]>) (name, data) -> { throw new UnsupportedOperationException(); });
                    } catch (ReflectiveOperationException failure) {
                        throw new IllegalStateException(failure);
                    }
                });
            } else {
                Class<?> api = Class.forName("org.quiltmc.loader.api.QuiltLoader");
                Class<?> mod = Class.forName("org.quiltmc.loader.api.ModContainer");
                Class<?> meta = Class.forName("org.quiltmc.loader.api.ModMetadataToBeMovedToPlugins");
                for (Object file : (Collection<?>) api.getMethod("getAllMods").invoke(null)) {
                    Object metadata = mod.getMethod("metadata").invoke(file);
                    for (Object resource : (Collection<?>) meta.getMethod("accessWideners").invoke(metadata))
                        guard.access((Path) mod.getMethod("getPath", String.class).invoke(file, resource), true);
                }
            }
        } catch (Exception | LinkageError failure) {
            guard.reject("unverified-access");
        }
    }

    public void postApply(String name, ClassNode node, String mixin, IMixinInfo info) {
        guard.apply(node);
    }
}
