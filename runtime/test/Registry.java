package axial.test;

import java.security.MessageDigest;
import java.util.HexFormat;

/** Run once with and once without the bridge on the same installed client classpath. */
public final class Registry {
    public static void main(String[] args) throws Exception {
        var console = System.out;
        boolean old = args[0].equals("1.21.1");
        String[] steps = old ? new String[]{"ab.a", "o.g", "akt.a", "akt.c"} : new String[]{
            "net.minecraft.SharedConstants.tryDetectVersion", "net.minecraft.CrashReport.preload",
            "net.minecraft.server.Bootstrap.bootStrap", "net.minecraft.client.ClientBootstrap.bootstrap",
            "net.minecraft.server.Bootstrap.validate"};
        for (String step : steps) {
            int dot = step.lastIndexOf('.');
            Class.forName(step.substring(0, dot)).getMethod(step.substring(dot + 1)).invoke(null);
        }
        var clock = Class.forName(old ? "akt" : "net.minecraft.server.Bootstrap")
            .getField(old ? "b" : "bootstrapDuration");
        console.println("Bootstrap ms " + clock.get(null));
        if (args.length > 1 && args[1].equals("enhanced")) {
            var hits = Class.forName("axial.Support").getDeclaredField("hits");
            hits.setAccessible(true);
            if (hits.getInt(null) <= 0) throw new AssertionError("No repeated face tests skipped");
        }
        String block = "net.minecraft.world.level.block.";
        String base = old ? "dtb$a" : block + "state.BlockBehaviour$BlockStateBase";
        var states = Class.forName(old ? "dfy" : block + "Block").getField(old ? "q" : "BLOCK_STATE_REGISTRY");
        var cache = Class.forName(base).getDeclaredField(old ? "a" : "cache");
        var faces = cache.getType().getDeclaredField(old ? "j" : "faceSturdy");
        cache.setAccessible(true);
        faces.setAccessible(true);
        var digest = MessageDigest.getInstance("SHA-256");
        int count = 0, checks = 0;
        for (Object state : (Iterable<?>) states.get(null)) {
            count++;
            Object data = cache.get(state);
            digest.update((byte) (data == null ? 2 : 3));
            if (data == null) continue;
            for (boolean value : (boolean[]) faces.get(data)) {
                digest.update((byte) (value ? 1 : 0));
                checks++;
            }
        }
        if (checks == 0) throw new AssertionError();
        console.println("Registry " + count + " " + checks + " " + HexFormat.of().formatHex(digest.digest()));
    }
}
