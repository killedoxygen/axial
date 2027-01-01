package bench;

/** Checks the signers without initializing client classes. */
public final class Entry {
    public static void main(String[] args) throws Exception {
        ClassLoader loader = Entry.class.getClassLoader();
        Class<?> main = Class.forName("net.minecraft.client.main.Main", false, loader);
        if (Boolean.getBoolean("bench.check")) {
            for (Class<?> c : new Class<?>[]{main,
                    Class.forName("net.minecraft.client.main.GameConfig", false, loader),
                    Class.forName("net.minecraft.client.Minecraft", false, loader)}) {
                System.out.printf("%s signed=%b sealed=%b%n", c.getSimpleName(),
                    c.getSigners() != null, c.getPackage().isSealed());
            }
            return;
        }
        main.getMethod("main", String[].class).invoke(null, (Object) args);
    }
}
