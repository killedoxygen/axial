import java.lang.reflect.*;
import java.util.*;

/** Looks for worlds of 1.7 to 1.12 whose path to the east crosses land only. It asks the game's own code for the biomes, four blocks at a time. Arguments: the names of the classes, then how many seeds. */
public class Seeds {
    public static void main(String[] a) throws Exception {
        Method boot = Class.forName(a[0]).getDeclaredMethod(a[1]);
        boot.setAccessible(true);
        boot.invoke(null);
        Class<?> layer = Class.forName(a[2]);
        Field usual = Class.forName(a[3]).getDeclaredField("b");
        usual.setAccessible(true);
        Method reset = Class.forName(a[4]).getDeclaredMethod("a"), make = null, ints = layer.getDeclaredMethod("a", int.class, int.class, int.class, int.class);
        reset.setAccessible(true);
        for (Method m : layer.getDeclaredMethods()) if (m.getParameterCount() == 3 && m.getParameterTypes()[0] == long.class && m.getReturnType().isArray()) make = m;
        make.setAccessible(true);
        List<String> found = new ArrayList<>();
        for (int seed = 1; seed <= Integer.parseInt(a[5]); seed++) {
            reset.invoke(null);
            Object land = ((Object[]) make.invoke(null, (long) seed, usual.get(null), make.getParameterTypes()[2] == String.class ? "" : null))[0];
            Map<Integer, Integer> kinds = new TreeMap<>();
            int sea = 0, high = 0, all = 0;
            // From 160 blocks west of the middle to 2,900 east of it, 160 to each side.
            for (int x = -40; x < 725; x += 45) {
                reset.invoke(null);
                int[] ids = (int[]) ints.invoke(land, x, -35, 45, 80);
                // The row is longer than what was asked for.
                for (int i = 0; i < 45 * 80; i++) {
                    int kind = ids[i] & 127;
                    all++;
                    if (kind == 0 || kind == 10 || kind == 24) sea++;
                    if (kind == 3 || kind == 20 || kind == 34) high++;
                    kinds.merge(kind, 1, Integer::sum);
                }
            }
            if (sea < all / 8 && high < all / 8) {
                List<Map.Entry<Integer, Integer>> most = new ArrayList<>(kinds.entrySet());
                most.sort((p, q) -> q.getValue() - p.getValue());
                int total = all;
                StringBuilder text = new StringBuilder();
                for (Map.Entry<Integer, Integer> e : most.subList(0, Math.min(9, most.size()))) text.append(' ').append(e.getKey()).append(':').append(100 * e.getValue() / total).append('%');
                found.add(String.format("sea %5.2f high %5.2f ", 100. * sea / all, 100. * high / all) + "seed " + seed + " biomes " + kinds.size() + text);
            }
        }
        Collections.sort(found);
        System.out.println(found.size() + " seeds with little sea");
        for (String line : found.subList(0, Math.min(25, found.size()))) System.out.println(line);
    }
}
