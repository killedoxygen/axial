package axial.load;

import cpw.mods.modlauncher.api.ITransformer;
import java.lang.reflect.*;
import java.nio.ByteBuffer;
import java.util.*;
import java.util.function.Function;

/**
 * Forge runs the scripts of mods at each start to learn which classes they change. The linked classes have those
 * changes. What the scripts said is known, so they only run once some other class needs one. This class joins the
 * package of the engine that runs them.
 */
final class Scripts {
    static final String QUESTION = "scripts";
    private static final String PACKAGE = "net.minecraftforge.coremod.";
    private static final List<Object> files = new ArrayList<>();
    private static List<ITransformer<?>> changes;
    private static boolean running;

    private Scripts() {}

    /** Whether the engine can leave this script for later. */
    static synchronized boolean later(Object file) { return !running && Found.about(QUESTION) != null && files.add(file); }

    /** What the scripts change, or null when the engine has to ask them. */
    static synchronized List<ITransformer<?>> known(Object engine) throws ReflectiveOperationException {
        ByteBuffer known = running ? null : Found.about(QUESTION);
        if (known == null) return null;
        Constructor<?> script = Class.forName(PACKAGE + "CoreMod").getDeclaredConstructors()[0];
        script.setAccessible(true);
        List<ITransformer<?>> all = new ArrayList<>();
        boolean same = known.getInt() == files.size();
        for (Iterator<Object> next = files.iterator(); same && next.hasNext();) {
            Object own = script.newInstance(next.next(), null);
            if (!(same = Found.text(known).equals(name(own)))) break;
            for (int i = known.getInt(); i > 0; i--) {
                Constructor<?> change = Class.forName(Found.text(known)).getConstructors()[0];
                String label = Found.text(known);
                Set<ITransformer.Target> targets = new HashSet<>();
                for (int j = known.getInt(); j > 0; j--) targets.add(target(Found.text(known), Found.text(known), Found.text(known), Found.text(known)));
                int index = all.size();
                Function<Object, Object> run = input -> run(engine, index, input);
                all.add((ITransformer<?>) change.newInstance(own, label, targets, run));
            }
        }
        if (same) return all;
        load(engine);
        return null;
    }

    static String name(Object script) throws ReflectiveOperationException {
        Class<?> type = script.getClass();
        Method file = type.getMethod("getFile");
        return file.getReturnType().getMethod("getOwnerId").invoke(file.invoke(script)) + " " + type.getMethod("getPath").invoke(script);
    }

    private static ITransformer.Target target(String type, String owner, String name, String descriptor) {
        switch (type) {
            case "CLASS": return ITransformer.Target.targetClass(owner);
            case "METHOD": return ITransformer.Target.targetMethod(owner, name, descriptor);
            case "FIELD": return ITransformer.Target.targetField(owner, name);
            default: throw new IllegalStateException(type);
        }
    }

    private static void load(Object engine) throws ReflectiveOperationException {
        running = true;
        for (Method load : engine.getClass().getDeclaredMethods()) if (load.getName().equals("loadCoreMod")) {
            load.setAccessible(true);
            for (Object file : files) load.invoke(engine, file);
        }
    }

    @SuppressWarnings("unchecked")
    private static Object run(Object engine, int index, Object input) {
        synchronized (Scripts.class) {
            if (changes == null) try {
                load(engine);
                changes = (List<ITransformer<?>>) engine.getClass().getMethod("initializeCoreMods").invoke(engine);
            } catch (ReflectiveOperationException failure) {
                throw new IllegalStateException(failure);
            }
        }
        // This one tracks its own script and reports its own errors.
        return ((ITransformer<Object>) changes.get(index)).transform(input, null);
    }
}
