package axial;

import axial.load.*;
import java.io.*;
import java.net.URI;
import java.nio.ByteBuffer;
import java.nio.channels.FileChannel;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.regex.Pattern;
import java.util.stream.Collectors;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.analysis.AnalyzerException;

import static axial.load.Table.*;
import static java.nio.file.StandardOpenOption.*;
import static org.objectweb.asm.Opcodes.*;

/** Turns what a loader returned into the table that serves it, and into the inputs of a class image. */
final class Linked {
    /** The part of a name that Mixin chooses anew for each run. */
    private static final Pattern RUN = Pattern.compile("md\\$?[0-9a-f]{6}\\$");

    private final TreeMap<String, byte[]> classes = new TreeMap<>();
    private final Set<String> plain = new HashSet<>(), signed = new HashSet<>();
    private final Map<String, Integer> origins = new HashMap<>();
    /** What the archives have for the classes of the game that something changed, or null where the loader does not say. */
    private final Map<String, byte[]> originals = new HashMap<>();
    private final Map<String, byte[]> facts = new TreeMap<>();
    /** Classes that only fit each other as they are here, by what connects them. */
    private final Map<String, Set<String>> groups = new HashMap<>();
    private byte[] decisions, answers;

    private Linked(Path record) throws IOException {
        var generated = new HashMap<String, String>();
        var children = new HashMap<String, Set<String>>();
        var aside = new HashSet<String>();
        var dropped = new HashSet<String>();
        try (var in = new DataInputStream(new BufferedInputStream(Files.newInputStream(record), 1 << 20))) {
            for (int length; (length = in.readUnsignedShort()) != 0;) {
                String name = new String(in.readNBytes(length), StandardCharsets.ISO_8859_1).replace('.', '/');
                int kind = in.readByte();
                if ((kind & 1) != 0) plain.add(name);
                if ((kind & 2) != 0) signed.add(name);
                if ((kind & 4) != 0) generated.put(name, name + "$axial$linked");
                if ((kind & 16) != 0) aside.add(name);
                origins.put(name, in.readUnsignedShort());
                byte[] bytes = in.readNBytes(in.readInt()), original = (kind & 8) != 0 ? in.readNBytes(in.readInt()) : null;
                if ((kind & 8) != 0) originals.putIfAbsent(name, original.length == 0 ? null : original);
                // Some archives keep a class under another name. No loader can define it.
                var reader = new ClassReader(bytes);
                if (!reader.getClassName().equals(name)) continue;
                if (classes.putIfAbsent(name, bytes) != null) throw new IOException("INVALID_RECORD");
                for (String parent : reader.getInterfaces()) children.computeIfAbsent(parent, key -> new HashSet<>()).add(name);
                if (reader.getSuperName() != null && !reader.getSuperName().equals("java/lang/Object")) children.computeIfAbsent(reader.getSuperName(), key -> new HashSet<>()).add(name);
            }
            for (int i = in.readInt(); i > 0; i--) dropped.add(in.readUTF().replace('.', '/'));
            decisions = in.readNBytes(in.readInt());
            answers = in.readNBytes(in.readInt());
            for (int left = in.readInt(); left > 0;) {
                byte[] question = in.readNBytes(in.readInt()), answer = in.readNBytes(in.readInt());
                facts.put(new String(question, StandardCharsets.UTF_8), answer);
                left -= question.length + answer.length + 8;
            }
            if (in.read() != -1 || classes.isEmpty()) throw new IOException("INVALID_RECORD");
        }
        byte[] properties = facts.remove(Found.PROPERTIES);
        hooks(new Hooks(classes, children, properties == null ? null : new String(properties, StandardCharsets.UTF_8).lines().collect(Collectors.toSet())), dropped);
        classes.keySet().removeAll(aside);
        accessors();
        classes.keySet().removeAll(dropped);
        for (var group : groups.values()) if (!classes.keySet().containsAll(group)) classes.keySet().removeAll(group);
        if (!generated.isEmpty()) separate(generated);
    }

    /** A mod can note something down when a class loads. That class then takes the path of the loader, or the whole game does. */
    private void hooks(Hooks hooks, Set<String> dropped) throws IOException {
        var named = new ArrayList<String>();
        try (var in = new DataInputStream(new ByteArrayInputStream(decisions))) {
            for (int i = in.readInt(); i > 0; i--) named.add(in.readUTF().replace('.', '/').replaceFirst("^\\$wrapper/", ""));
        }
        // Mods with one archive for every loader bring such classes to Fabric as well, where nothing runs them.
        for (String name : hooks.transformers(named, facts.containsKey(Found.SAME))) if (notes(hooks, name)) throw new IOException("TRANSFORMER_NOTES_DOWN");
        byte[] plugins = facts.remove(Found.HOOKS);
        if (plugins != null) new String(plugins, StandardCharsets.UTF_8).lines().forEach(line -> {
            var names = List.of(line.replace('.', '/').split(" "));
            if (notes(hooks, names.get(0))) dropped.addAll(names.subList(1, names.size()));
        });
    }

    private static boolean notes(Hooks hooks, String type) {
        var beyond = hooks.beyond(type);
        if (!beyond.isEmpty()) System.out.println(type + " Refusal[code=NOTES_DOWN, symbol=" + beyond + "]");
        return !beyond.isEmpty();
    }

    /** An interface of Mixin can call a method that it added to a class of the game, under the name of that run. */
    private void accessors() {
        classes.forEach((name, bytes) -> {
            var reader = new ClassReader(bytes);
            if ((reader.getAccess() & ACC_INTERFACE) == 0 || plain.contains(name)) return;
            var group = new TreeSet<>(Set.of(name));
            reader.accept(new ClassVisitor(ASM9) {
                @Override public MethodVisitor visitMethod(int access, String method, String desc, String signature, String[] thrown) {
                    return new MethodVisitor(ASM9) {
                        @Override public void visitMethodInsn(int opcode, String owner, String called, String type, boolean api) {
                            if (RUN.matcher(called).find()) group.add(owner);
                        }
                    };
                }
            }, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            if (group.size() > 1) join(name, group);
        });
    }

    private void join(String id, Set<String> group) {
        for (var other : List.copyOf(groups.values())) if (!Collections.disjoint(group, other)) group.addAll(other);
        groups.put(id, group);
        groups.replaceAll((known, other) -> Collections.disjoint(group, other) ? other : group);
    }

    /** A class that still meets Mixin during Play can bring generated classes with the same names and other contents. */
    private void separate(Map<String, String> generated) {
        var names = new SimpleRemapper(ASM9, generated);
        for (String name : List.copyOf(classes.keySet())) {
            var reader = new ClassReader(classes.get(name));
            if (Collections.disjoint(Facts.named(reader), generated.keySet())) continue;
            var writer = new ClassWriter(0);
            reader.accept(new ClassRemapper(writer, names), 0);
            classes.remove(name);
            classes.put(generated.getOrDefault(name, name), writer.toByteArray());
        }
    }

    static void table(Path record, Path output, List<String> archives) throws IOException {
        var linked = new Linked(record);
        linked.classes.computeIfPresent(Sound.LIBRARY, (name, bytes) -> Sound.share(bytes));
        var edited = Library.edit(linked.classes, linked.plain);
        int java = Integer.getInteger("axial.java");
        linked.change(java, archives);
        linked.learn("together", linked.groups.values().stream().distinct().filter(group -> group.size() > 1).map(group -> String.join(" ", group)).collect(Collectors.joining("\n")));
        if (!linked.classes.containsKey(GAME + "$axial$Assets")) linked.facts.remove(Found.FILES);
        if (java > 8) {
            linked.raise(new Program(new Inputs(java, linked.classes)));
            var open = new TreeMap<>(linked.classes);
            // The loader gives a generated class no signers, so it cannot join a signed package.
            open.keySet().removeAll(linked.signed);
            var lambdas = new Lambdas(new Inputs(java, open));
            for (var entry : lambdas.classes.entrySet()) {
                String name = entry.getKey();
                int generated = name.indexOf("$axial$");
                if (generated >= 0 && linked.plain.contains(name.substring(0, generated))) linked.plain.add(name);
                linked.classes.put(name, entry.getValue());
            }
        }
        linked.order(new Inputs(java, linked.classes));
        linked.learn("edited", linked.classes.keySet().stream().filter(name -> edited.containsKey(source(name))).map(name -> name + " " + edited.get(source(name))).collect(Collectors.joining("\n")));
        linked.write(output);
        System.out.println(linked.classes.size());
    }

    /**
     * Make Axial's own changes to the game that the mods left. Its helpers move in with the game, where every loader
     * finds them.
     */
    private void change(int java, List<String> archives) throws IOException {
        // A signed package takes no other classes.
        if (!classes.containsKey(GAME) || signed.contains(GAME)) return;
        var own = new HashSet<Integer>();
        for (String name : classes.keySet()) if (name.startsWith("net/minecraft/") && !plain.contains(name)) own.add(origins.get(name));
        Compiler.Result result;
        try {
            result = Compiler.run(new Inputs(java, classes, originals, name -> !plain.contains(name) && own.contains(origins.get(name))
                && (name.startsWith("net/minecraft/") || name.startsWith("com/mojang/"))).behind(archives), Families.LOADED);
        } catch (Exception failure) {
            // The game works without them.
            System.out.println("UNCHANGED " + failure);
            return;
        }
        var helpers = new HashMap<String, String>();
        for (String name : result.classes().keySet()) if (name.startsWith(HELPERS)) helpers.put(name, GAME + "$axial$" + name.substring(HELPERS.length()));
        var names = new SimpleRemapper(ASM9, helpers);
        result.classes().forEach((name, bytes) -> {
            var writer = new ClassWriter(0);
            new ClassReader(bytes).accept(new ClassRemapper(writer, names), 0);
            classes.put(helpers.getOrDefault(name, name), writer.toByteArray());
        });
        for (var part : result.capabilities()) {
            System.out.println(part.id() + " " + (part.refusalReason() == null ? part.adapter() : part.refusalReason()));
            if (part.refusalReason() != null) continue;
            // One change can rely on another one.
            var group = new TreeSet<>(part.ownedClasses());
            for (String id : part.requires()) group.addAll(groups.get(id));
            join(part.id(), group);
        }
    }

    /** A class image holds no class older than Java 6. That format only adds what the platform otherwise infers at each start. */
    private void raise(Program program) {
        classes.replaceAll((name, bytes) -> {
            if (new ClassReader(bytes).readUnsignedShort(6) >= Opcodes.V1_6) return bytes;
            var writer = new ClassWriter(ClassWriter.COMPUTE_FRAMES) {
                @Override protected String getCommonSuperClass(String a, String b) { return program.common(a, b); }
            };
            try {
                new ClassReader(bytes).accept(new ClassVisitor(ASM9, writer) {
                    @Override public void visit(int version, int access, String type, String signature, String parent, String[] interfaces) {
                        super.visit(Opcodes.V1_6, access, type, signature, parent, interfaces);
                    }

                    @Override public MethodVisitor visitMethod(int access, String method, String desc, String signature, String[] thrown) {
                        return new JSRInlinerAdapter(super.visitMethod(access, method, desc, signature, thrown), access, method, desc, signature, thrown);
                    }
                }, ClassReader.SKIP_FRAMES);
                byte[] raised = writer.toByteArray();
                return Emitter.verify(program, raised, method -> true).isEmpty() ? raised : bytes;
            } catch (AnalyzerException | RuntimeException unproven) {
                return bytes;
            }
        });
    }

    /** The classes in the order in which the game starts them, and then those of the mods. */
    private void order(Inputs inputs) throws IOException {
        var order = new ClassOrder(inputs);
        learn("order", String.join("\n", order.from(GAME, "main([Ljava/lang/String;)V")));
        learn("order of mods", String.join("\n", order.mods()));
    }

    private void learn(String question, String answer) throws IOException {
        if (answer.isEmpty()) return;
        var text = new ByteArrayOutputStream();
        Found.text(new DataOutputStream(text), answer.replace('/', '.'));
        facts.put(question, text.toByteArray());
    }

    private void write(Path output) throws IOException {
        var learned = new ByteArrayOutputStream();
        for (var fact : facts.entrySet()) {
            var out = new DataOutputStream(learned);
            Found.text(out, fact.getKey());
            out.writeInt(fact.getValue().length);
            out.write(fact.getValue());
        }
        int capacity = Integer.highestOneBit(classes.size() * 2) * 2;
        var slots = ByteBuffer.allocate(capacity * 8);
        long offset = HEADER + (long) capacity * 8;
        for (var entry : classes.entrySet()) {
            String name = entry.getKey().replace('/', '.');
            int hash = name.hashCode(), slot = (hash ^ hash >>> 16) & capacity - 1;
            while (slots.getInt(slot * 8) != 0) slot = slot + 1 & capacity - 1;
            slots.putInt(slot * 8, (int) offset).putInt(slot * 8 + 4, hash);
            offset += 9 + name.length() + entry.getValue().length;
            if (offset > Integer.MAX_VALUE - (1 << 20)) throw new IOException("TABLE_LIMIT");
        }
        try (var out = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(output, CREATE_NEW), 1 << 20))) {
            int most = origins.values().stream().mapToInt(Integer::intValue).max().orElse(0);
            for (int value : new int[]{MAGIC, capacity, (int) offset, decisions.length, answers.length, learned.size(), most}) out.writeInt(value);
            out.write(slots.array());
            for (var entry : classes.entrySet()) {
                out.writeShort(entry.getKey().length());
                out.write(entry.getKey().replace('/', '.').getBytes(StandardCharsets.ISO_8859_1));
                out.writeByte(plain.contains(entry.getKey()) ? 1 : 0);
                out.writeShort(origins.getOrDefault(source(entry.getKey()), 0));
                out.writeInt(entry.getValue().length);
                out.write(entry.getValue());
            }
            out.write(decisions);
            out.write(answers);
            learned.writeTo(out);
        }
    }

    /** The classes of a table, by internal name. */
    static Map<String, byte[]> read(Path table) throws IOException {
        var found = new TreeMap<String, byte[]>();
        try (var source = FileChannel.open(table, READ)) {
            var data = source.map(FileChannel.MapMode.READ_ONLY, 0, source.size());
            if (data.getInt(0) != MAGIC) throw new IOException("INVALID_TABLE");
            data.position(HEADER + data.getInt(4) * 8);
            while (data.position() < data.getInt(8)) {
                byte[] name = new byte[data.getChar()];
                data.get(name).position(data.position() + 3);
                byte[] bytes = new byte[data.getInt()];
                data.get(bytes);
                found.put(new String(name, StandardCharsets.ISO_8859_1).replace('.', '/'), bytes);
            }
        }
        return found;
    }

    /**
     * What the platform needs to parse these classes ahead of time: their archive and their names, supertypes first.
     * Names come from class files alone, so nothing has to run.
     */
    static void image(Path table, Path folder, List<String> archives, List<String> libraries, boolean sources) throws IOException {
        var classes = Files.isRegularFile(table) ? read(table) : Map.<String, byte[]>of();
        Path archive = folder.resolve(ARCHIVE);
        try (var zip = new ZipOutputStream(new BufferedOutputStream(Files.newOutputStream(archive, CREATE_NEW), 1 << 20))) {
            for (var entry : classes.entrySet()) Delivery.write(zip, entry.getKey() + ".class", entry.getValue(), true);
        }
        try (var out = new PrintWriter(Files.newBufferedWriter(folder.resolve("classes.lst"), CREATE_NEW));
             var second = sources || classes.isEmpty() ? null : new PrintWriter(Files.newBufferedWriter(folder.resolve("second.lst"), CREATE_NEW));
             var platform = FileSystems.newFileSystem(URI.create("jrt:/"), Map.of("java.home", System.getProperty("axial.home")))) {
            var names = new Names(classes, used(archives, libraries, classes), platform, out, second);
            var directives = names.defaults(Path.of(System.getProperty("axial.home"), "lib", "classlist"));
            names.all();
            directives.forEach(out::println);
        }
    }

    /** Whether a list may name the classes of a loader. On Windows, Java 17 refuses it and {@link Image} loads them. */
    static boolean sources(int java) { return File.separatorChar == '/' || java > 17; }

    /** Relative to the folder of the list, because the platform ends this name at its first space. */
    private static final String ARCHIVE = "linked.jar";
    private static final String GAME = Startup.MAIN, HELPERS = "axial/runtime/";
    private static final int LARGE = 5000;
    /** A trial keeps their windows hidden. The VM lets nobody change a class that it takes from an image with a source. */
    private static final Set<String> WINDOWS = Set.of("org/lwjgl/glfw/GLFW", "org/lwjgl/sdl/SDLVideo");

    /**
     * What a game can ask for, out of the archives that the image can read and the classes that a loader serves. A
     * game uses few of the thousands of classes in its largest library, and Java 17 writes no image at all for a list
     * that gets too long, so that library only adds what others reach. Nobody asks for the original client when a
     * loader serves its own.
     */
    static Map<String, byte[]> used(List<String> archives, List<String> libraries, Map<String, byte[]> linked) throws IOException {
        var used = new TreeMap<String, byte[]>();
        var large = new HashMap<String, byte[]>();
        var pending = new ArrayDeque<byte[]>();
        var all = new LinkedHashSet<>(archives);
        all.addAll(libraries);
        for (String file : all) try (var zip = new ZipFile(file)) {
            boolean game = zip.getEntry(GAME + ".class") != null, readable = archives.contains(file);
            if (game && linked.containsKey(GAME)) continue;
            var own = Collections.list(zip.entries()).stream().filter(entry -> Link.code(entry.getName())).toList();
            boolean whole = own.size() < LARGE || game;
            if (whole && !readable) continue;
            for (var entry : own) {
                String name = entry.getName().substring(0, entry.getName().length() - 6);
                if (!readable && !linked.containsKey(name)) continue;
                byte[] bytes = zip.getInputStream(entry).readAllBytes();
                if (!whole) large.putIfAbsent(name, bytes);
                else if (used.putIfAbsent(name, bytes) == null) pending.add(bytes);
            }
        }
        linked.forEach((name, bytes) -> {
            int generated = name.indexOf("$axial$");
            if (large.containsKey(generated < 0 ? name : name.substring(0, generated))) large.put(name, bytes);
            else if (used.putIfAbsent(name, bytes) == null) pending.add(bytes);
        });
        if (large.isEmpty()) return used;
        for (byte[] bytes; (bytes = pending.poll()) != null;) for (String name : Facts.named(new ClassReader(bytes)))
            if (large.containsKey(name) && used.putIfAbsent(name, large.get(name)) == null) pending.add(large.get(name));
        return used;
    }

    /** The modules of its own loader in Java 17, as far as a game can meet them. */
    private static final Set<String> OWN = Set.of("java.base", "java.datatransfer", "java.desktop", "java.instrument", "java.logging", "java.management",
        "java.management.rmi", "java.naming", "java.prefs", "java.rmi", "java.security.sasl", "java.xml", "jdk.internal.vm.ci", "jdk.jfr", "jdk.management",
        "jdk.management.agent", "jdk.net", "jdk.nio.mapmode", "jdk.sctp", "jdk.unsupported");

    private static final class Names {
        private final Map<String, byte[]> linked, used;
        private final FileSystem platform;
        private final int newest;
        /** With a second list, the first one only takes classes of Java's own loader. */
        private final PrintWriter out, second;
        private final Map<String, Integer> ids = new HashMap<>();
        /** Which classes are interfaces, except for those of the platform. */
        private final Map<String, Boolean> interfaces = new HashMap<>();
        private final Set<String> refused = new HashSet<>();
        private final Map<String, String> system = new TreeMap<>();

        Names(Map<String, byte[]> linked, Map<String, byte[]> used, FileSystem platform, PrintWriter out, PrintWriter second) throws IOException {
            this.linked = linked;
            this.used = used;
            this.platform = platform;
            newest = version(Files.readAllBytes(platform.getPath("/modules/java.base/java/lang/Object.class")));
            this.out = out;
            this.second = second;
            for (String module : List.of("java.base", "java.xml", "java.management", "jdk.management", "java.logging", "java.naming",
                    "java.net.http", "jdk.zipfs", "jdk.crypto.ec", "jdk.unsupported", "java.desktop", "java.sql", "java.security.jgss", "java.security.sasl")) {
                Path root = platform.getPath("/modules/" + module);
                if (Files.isDirectory(root)) try (var files = Files.walk(root)) {
                    for (var file : (Iterable<Path>) files::iterator) {
                        String name = root.relativize(file).toString();
                        if (name.endsWith(".class") && !name.endsWith("-info.class")) system.put(name.substring(0, name.length() - 6), module);
                    }
                }
            }
        }

        /** The platform's own list, whose directives must follow every class. */
        List<String> defaults(Path list) throws IOException {
            var directives = new ArrayList<String>();
            for (String line : Files.readAllLines(list)) {
                if (line.startsWith("@")) directives.add(line);
                else if (!line.isBlank() && !line.startsWith("#")) add(line.split(" ")[0]);
            }
            return directives;
        }

        void all() {
            for (String name : used.keySet()) if (!linked.containsKey(name) || second == null && !WINDOWS.contains(name)) add(name);
            for (String name : system.keySet()) if (name.startsWith("java/") || name.startsWith("sun/") || name.startsWith("com/sun/")
                || name.startsWith("jdk/internal/") || name.startsWith("jdk/nio/")) add(name);
        }

        /** The platform skips a class that it can't load, and then ends at the first one that names it. */
        private boolean add(String name) {
            if (ids.containsKey(name)) return true;
            if (!refused.add(name)) return false;
            boolean own = linked.containsKey(name);
            byte[] bytes = own ? linked.get(name) : used.get(name);
            String line = name + " id: ", module = null;
            if (bytes != null) {
                // From another archive than its class path, the platform parses older classes only when they load.
                int version = version(bytes);
                if (version > newest || own && version < V1_6) return false;
                var reader = new ClassReader(bytes);
                if (!holds(reader.getSuperName(), own, false)) return false;
                for (String api : reader.getInterfaces()) if (!holds(api, own, true)) return false;
                interfaces.put(name, (reader.getAccess() & ACC_INTERFACE) != 0);
                line += ids.size();
                if (own) {
                    line += " super: " + ids.get(reader.getSuperName());
                    if (reader.getInterfaces().length > 0) line += " interfaces:";
                    for (String api : reader.getInterfaces()) line += " " + ids.get(api);
                    line += " source: " + ARCHIVE;
                }
            } else if ((module = module(name)) != null) line += ids.size();
            else return false;
            refused.remove(name);
            ids.put(name, ids.size());
            if (second == null || module != null && OWN.contains(module)) out.println(line);
            else second.println(name.replace('/', '.'));
            return true;
        }

        /**
         * Whether a class can build on this one. The class path never sees what the loader serves, and another
         * version of a library may have turned an interface into a class.
         */
        private boolean holds(String parent, boolean own, boolean asInterface) {
            return add(parent) && (own || !linked.containsKey(parent)) && interfaces.getOrDefault(parent, asInterface) == asInterface;
        }

        /**
         * Classes with preview features have a higher version than any Java. No game turns them on.
         */
        private static int version(byte[] type) {
            int version = ByteBuffer.wrap(type).getInt(4);
            return (version & V_PREVIEW) == V_PREVIEW ? Integer.MAX_VALUE : version & 0xffff;
        }

        /** The module of a class of the platform. */
        private String module(String name) {
            int split = name.lastIndexOf('/');
            if (system.containsKey(name) || split < 0) return system.get(name);
            try (var modules = Files.list(platform.getPath("/packages/" + name.substring(0, split).replace('/', '.')))) {
                return modules.map(module -> module.getFileName().toString()).filter(module -> Files.exists(platform.getPath("/modules/" + module + "/" + name + ".class")))
                    .findFirst().orElse(null);
            } catch (IOException absent) {
                return null;
            }
        }
    }
}
