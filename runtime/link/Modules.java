package axial.link;

import java.net.URI;
import java.util.*;
import cpw.mods.modlauncher.Launcher;
import cpw.mods.modlauncher.api.*;
import cpw.mods.modlauncher.serviceapi.ILaunchPluginService;

/** ModLauncher finds its services in modules since version 9. */
final class Modules {
    private Modules() {}

    static Set<URI> services() {
        var found = new HashSet<URI>();
        var layers = Launcher.INSTANCE.findLayerManager().orElseThrow();
        for (var layer : List.of(IModuleLayerManager.Layer.BOOT, IModuleLayerManager.Layer.SERVICE))
            for (var module : layers.getLayer(layer).orElseThrow().configuration().modules()) {
                if (module.name().equals(Modules.class.getModule().getName())) continue;
                var ref = module.reference();
                if (ref.descriptor().provides().stream().anyMatch(p -> p.service().equals(ITransformationService.class.getName())
                    || p.service().equals(ILaunchPluginService.class.getName()))) found.add(ref.location().orElseThrow());
            }
        return found;
    }
}
