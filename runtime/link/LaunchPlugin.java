package axial.link;

import java.io.*;
import java.lang.reflect.Field;
import java.net.URI;
import java.nio.file.*;
import java.util.*;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.ClassNode;
import cpw.mods.modlauncher.Launcher;
import cpw.mods.modlauncher.api.ITransformationService;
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

    /** Forge 1.13 calls this one. It also does so for a class that it only looks at, which would use up the edit. */
    public boolean processClass(Phase phase, ClassNode node, Type type) { return false; }

    private boolean checked;

    private synchronized void checkTransforms() {
        if (checked) return;
        try {
            verifyServices();
        } catch (Exception | LinkageError unavailable) {
            guard.reject("unverified-" + unavailable.getClass().getSimpleName());
        }
        checked = true;
    }

    private void verifyServices() throws Exception {
        for (URI service : services()) if (!guard.compiledLibrary(archive(service))) {
            guard.reject("foreign-service");
            return;
        }
        String platform = guard.backend.equals("forge") ? "minecraftforge" : "neoforged";
        Class<?> loader = Class.forName("net." + platform + ".fml.loading.FMLLoader");
        Object list = loader.getMethod("getLoadingModList").invoke(null);
        List<?> files = (List<?>) list.getClass().getMethod("getModFiles").invoke(list);
        if (files.size() > 4096) throw new IOException();
        for (Object info : files) {
            Object file = info.getClass().getMethod("getFile").invoke(info);
            Class<?> type = file.getClass();
            for (Object path : accessTransformers(file))
                guard.access(Files.newInputStream((Path) path), false);
            boolean opaque = !((List<?>) type.getMethod("getCoreMods").invoke(file)).isEmpty();
            for (Class<?> service : Arrays.asList(ITransformationService.class, ILaunchPluginService.class))
                opaque |= Files.exists(resource(file, "META-INF", "services", service.getName()));
            if (opaque && !guard.compiledLibrary((Path) type.getMethod("getFilePath").invoke(file))) {
                guard.reject("foreign-transformer");
                return;
            }
        }
    }

    /** The archives of everything else that could change a class. */
    private static Set<URI> services() throws Exception {
        try {
            Class.forName("cpw.mods.modlauncher.api.IModuleLayerManager");
            return Modules.services();
        } catch (ClassNotFoundException early) { /* Its services come from the class path or from a mod. */ }
        List<Object> services = new ArrayList<>(((Map<?, ?>) field(field(Launcher.INSTANCE, "launchPlugins"), "plugins")).values());
        for (Object service : ((Map<?, ?>) field(field(Launcher.INSTANCE, "transformationServicesHandler"), "serviceLookup")).values())
            services.add(field(service, "service"));
        Set<URI> archives = new HashSet<>();
        for (Object service : services)
            if (!(service instanceof LaunchPlugin)) archives.add(service.getClass().getProtectionDomain().getCodeSource().getLocation().toURI());
        return archives;
    }

    private static Object field(Object owner, String name) throws ReflectiveOperationException {
        Field field = owner.getClass().getDeclaredField(name);
        field.setAccessible(true);
        return field.get(owner);
    }

    /** The archive that a file system inside it is named after. A union has a number behind that name, and its classes are closed in early loaders. */
    private static Path archive(URI location) {
        String name = location.toString();
        switch (location.getScheme()) {
            case "union": return file("file" + name.substring(5, name.lastIndexOf("%23")));
            case "jar": return file(name.substring(4, name.lastIndexOf('!')));
            default: return file(name);
        }
    }

    /** A path refuses an address that has letters outside ASCII. A file does not. */
    private static Path file(String address) { return new File(URI.create(address)).toPath(); }

    private static Path resource(Object file, String... parts) throws ReflectiveOperationException {
        try {
            return (Path) file.getClass().getMethod("findResource", String[].class).invoke(file, (Object) parts);
        } catch (NoSuchMethodException early) {
            return (Path) file.getClass().getMethod("findResource", String.class).invoke(file, String.join("/", parts));
        }
    }

    /** Early loaders know one per mod. */
    private static Collection<?> accessTransformers(Object file) throws ReflectiveOperationException {
        try {
            return (List<?>) file.getClass().getMethod("getAccessTransformers").invoke(file);
        } catch (NoSuchMethodException early) {
            Optional<?> only = (Optional<?>) file.getClass().getMethod("getAccessTransformer").invoke(file);
            return only.isPresent() ? Collections.singleton(only.get()) : Collections.emptyList();
        }
    }
}
