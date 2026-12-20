package axial.link;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.ClassNode;
import cpw.mods.modlauncher.Launcher;
import cpw.mods.modlauncher.api.IModuleLayerManager.Layer;
import cpw.mods.modlauncher.serviceapi.ILaunchPluginService;

public final class LaunchPlugin implements ILaunchPluginService {
    private final Guard guard;

    public LaunchPlugin() {
        Guard loaded;
        try { loaded = new Guard(); }
        catch (IOException | RuntimeException unavailable) { loaded = null; }
        guard = loaded;
    }

    public String name() { return "axial_runtime"; }

    public EnumSet<Phase> handlesClass(Type type, boolean empty) {
        return guard != null && !empty && guard.owns(type.getInternalName())
            ? EnumSet.of(Phase.AFTER) : EnumSet.noneOf(Phase.class);
    }

    public boolean processClass(Phase phase, ClassNode node, Type type, String reason) {
        if (!"classloading".equals(reason)) return false;
        checkTransforms();
        return guard.apply(node);
    }

    private boolean checked;

    private synchronized void checkTransforms() {
        if (checked) return;
        try {
            verifyServices();
        } catch (Exception | LinkageError unavailable) {
            guard.reject("unverified-transformers");
        }
        checked = true;
    }

    private void verifyServices() throws Exception {
        var layers = Launcher.INSTANCE.findLayerManager().orElseThrow();
        for (var layer : List.of(Layer.BOOT, Layer.SERVICE)) {
            for (var module : layers.getLayer(layer).orElseThrow().configuration().modules()) {
                if (module.name().equals(getClass().getModule().getName())) continue;
                var ref = module.reference();
                if (ref.descriptor().provides().stream().noneMatch(p ->
                        p.service().equals("cpw.mods.modlauncher.api.ITransformationService")
                        || p.service().equals(ILaunchPluginService.class.getName()))) continue;
                Path path = Path.of(ref.location().orElseThrow());
                var fs = path.getFileSystem();
                if (fs.provider().getScheme().equals("union"))
                    path = (Path) fs.getClass().getMethod("getPrimaryPath").invoke(fs);
                if (!guard.compiledLibrary(path)) {
                    guard.reject("foreign-service");
                    return;
                }
            }
        }
        String platform = guard.backend.equals("forge") ? "minecraftforge" : "neoforged";
        var loader = Class.forName("net." + platform + ".fml.loading.FMLLoader");
        Object list = loader.getMethod("getLoadingModList").invoke(null);
        var files = (List<?>) list.getClass().getMethod("getModFiles").invoke(list);
        if (files.size() > 4096) throw new IOException();
        for (Object info : files) {
            Object file = info.getClass().getMethod("getFile").invoke(info);
            var type = file.getClass();
            for (Object path : (List<?>) type.getMethod("getAccessTransformers").invoke(file))
                guard.access((Path) path, false);
            boolean opaque = !((List<?>) type.getMethod("getCoreMods").invoke(file)).isEmpty();
            for (String service : List.of("api.ITransformationService", "serviceapi.ILaunchPluginService")) {
                String[] parts = {"META-INF", "services", "cpw.mods.modlauncher." + service};
                Path entry = (Path) type.getMethod("findResource", String[].class).invoke(file, (Object) parts);
                opaque |= Files.exists(entry);
            }
            if (opaque && !guard.compiledLibrary((Path) type.getMethod("getFilePath").invoke(file))) {
                guard.reject("foreign-transformer");
                return;
            }
        }
    }
}
