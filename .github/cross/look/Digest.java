import java.io.*;
import java.lang.reflect.*;
import java.nio.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.function.*;
import java.util.stream.*;
import java.util.zip.*;

/** Writes down what the game made of its files, one line per thing, so that two starts compare line by line. */
final class Digest extends World {
    private final Deep deep = new Deep();
    private PrintWriter to;
    private int lines;
    /** Names a later look at the same things. */
    private String again = "";

    interface Part { void write() throws Exception; }

    private void line(String key, Object value) { to.println(key.replaceAll("[\n\t]", " ").replaceAll("@[0-9a-f]{5,}", "") + "\t" + value); lines++; }

    private void part(String name, Part part) throws Exception {
        long start = System.nanoTime();
        lines = 0;
        try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(Look.out + "." + again + name + ".gz")), "UTF-8"))) {
            to = out;
            part.write();
        } catch (Throwable t) {
            StackTraceElement at = t.getStackTrace().length == 0 ? null : t.getStackTrace()[0];
            Look.say("part " + name + " broke " + t + " " + at + " " + Arrays.stream(t.getStackTrace()).filter(e -> e.getClassName().equals("Digest")).findFirst().orElse(null));
        }
        Look.say("part " + name + " " + lines + " lines " + (System.nanoTime() - start) / 1000000 + " ms");
    }

    void run() throws Exception {
        title();
        Thread.sleep(2500);
        Throwable[] failure = {null};
        // Deep content needs a deep stack.
        Thread worker = new Thread(null, () -> { try { work(); } catch (Throwable t) { failure[0] = t; } }, "Look worker", 1L << 29);
        worker.setDaemon(true);
        worker.start();
        worker.join();
        if (failure[0] != null) throw new Exception(failure[0]);
    }

    private void work() throws Exception {
        for (String step : Look.plan.getProperty("steps").split(";")) {
            String[] s = step.trim().split(" ");
            Look.say("step " + s[0]);
            switch (s[0]) {
                case "title": client(); break;
                case "join": join(s[1]); break;
                case "command": command(step.trim().substring(8)); break;
                case "server": server_(); break;
                case "at": fly(Double.parseDouble(s[1]), Double.parseDouble(s[2]), Double.parseDouble(s[3]), Float.parseFloat(s[4]), Float.parseFloat(s[5])); break;
                case "picture": picture(s[1]); break;
                case "digest": again = s[1] + "-"; client(); again = ""; break;
                case "file": command(java.nio.file.Files.readAllLines(new File(s[1]).toPath()).toArray(new String[0])); break;
                case "reload": attempt_(() -> reload()); break;
                case "pack": attempt_(() -> pack(s[1], s[2].equals("on"))); break;
                case "language": attempt_(() -> language(s[1])); break;
                case "shader": attempt_(() -> shader(s[1].equals("on"))); break;
                case "screen":
                    on(game, () -> {
                        Object screen = G.c("LanguageSelectScreen").getConstructors()[0].newInstance(G.get(game, "Minecraft.screen"), G.get(game, "Minecraft.options"), G.call(game, "Minecraft.getLanguageManager"));
                        G.call(game, "Minecraft.setScreen", screen);
                        return null;
                    });
                    break;
                case "sleep": Thread.sleep((long) (1000 * Double.parseDouble(s[1]))); break;
                case "stop":
                    on(game, () -> { G.call(game, "Minecraft.stop"); return null; });
                    Look.say("stopping");
                    Thread.sleep(120000);
                    break;
                default: throw new Exception(step);
            }
        }
    }

    // What a player changes while the world is open.

    private void attempt_(Part work) { try { work.write(); } catch (Throwable t) { Look.say("step broke " + t); } }

    private void reload() throws Exception {
        Look.say("reload");
        ((Future<?>) on(game, () -> G.call(game, "Minecraft.reloadResourcePacks"))).get(600, TimeUnit.SECONDS);
        while (G.get(game, "Minecraft.overlay") != null) Thread.sleep(50);
        Look.say("reloaded");
        Thread.sleep(2000);
    }

    @SuppressWarnings("unchecked") private void pack(String part, boolean use) throws Exception {
        Object packs = G.call(game, "Minecraft.getResourcePackRepository");
        on(game, () -> {
            G.call(packs, "PackRepository.reload");
            List<String> chosen = new ArrayList<>((Collection<String>) G.call(packs, "PackRepository.getSelectedIds"));
            for (String id : (Collection<String>) G.call(packs, "PackRepository.getAvailableIds")) if (id.contains(part)) { chosen.remove(id); if (use) chosen.add(id); }
            G.call(packs, "PackRepository.setSelected", chosen);
            Look.say("packs " + G.call(packs, "PackRepository.getSelectedIds"));
            return null;
        });
        reload();
    }

    private void language(String code) throws Exception {
        on(game, () -> {
            Object manager = G.call(game, "Minecraft.getLanguageManager"), chosen = code;
            try { G.m("LanguageManager.setSelected", code); } catch (NoSuchElementException older) { chosen = G.call(manager, "LanguageManager.getLanguage", code); }
            G.call(manager, "LanguageManager.setSelected", chosen);
            G.f("Options.languageCode").set(G.get(game, "Minecraft.options"), code);
            return null;
        });
        reload();
    }

    /** Through the door that Iris and Oculus have for other mods. */
    private void shader(boolean use) throws Exception {
        on(game, () -> {
            Class<?> api = Class.forName("net.irisshaders.iris.api.v0.IrisApi", true, G.loader);
            Object iris = api.getMethod("getInstance").invoke(null), config = api.getMethod("getConfig").invoke(iris);
            Class.forName("net.irisshaders.iris.api.v0.IrisApiConfig", true, G.loader).getMethod("setShadersEnabledAndApply", boolean.class).invoke(config, use);
            Look.say("shader " + api.getMethod("isShaderPackInUse").invoke(iris));
            return null;
        });
        Thread.sleep(5000);
    }

    // What the client made of its files.

    private void client() throws Exception {
        Look.say("proofs " + System.getProperty("axial.proofs"));
        part("registries", this::registries);
        part("states", this::states);
        part("atlases", this::atlases);
        part("textures", this::textures);
        part("models", this::models);
        part("detail", this::detail);
        part("sounds", this::sounds);
        part("language", this::language);
        part("fonts", this::fonts);
        part("shaders", this::shaders);
        part("assets", () -> resources(G.call(game, "Minecraft.getResourceManager"), "blockstates", "models", "textures", "lang", "sounds", "font", "shaders", "particles", "texts", "atlases", "optifine", "geo", "animations"));
        part("things", this::things);
        part("classes", this::classes);
    }

    private static Iterable<?> all(Object registry) { return (Iterable<?>) registry; }

    private Object builtin() throws Exception { return G.get(null, G.has("BuiltInRegistries") ? "BuiltInRegistries.REGISTRY" : "Registry.REGISTRY"); }

    private void registries() throws Exception {
        for (Object registry : all(builtin())) {
            Object name = G.call(builtin(), "Registry.getKey", registry);
            int count = 0;
            for (Object value : all(registry)) {
                Object key = G.call(registry, "Registry.getKey", value);
                deep.names.put(value, name + "/" + key);
                line(name + " " + key, G.call(registry, "Registry.getId", value) + " " + Deep.clean(value.getClass().getName()));
                count++;
            }
            line(name + " count", count);
        }
    }

    private Object[] sides;
    private Method quads, create;

    private void states() throws Exception {
        Object registry = G.get(null, "Block.BLOCK_STATE_REGISTRY"), empty = G.get(null, "EmptyBlockGetter.INSTANCE"), zero = G.get(null, "BlockPos.ZERO");
        sides = G.c("Direction").getEnumConstants();
        Object[] supports = G.c("SupportType").getEnumConstants();
        String b = "BlockBehaviour$BlockStateBase.";
        Object probe = all(registry).iterator().next();
        List<Method> shapes = new ArrayList<>(), facts = new ArrayList<>(), own = new ArrayList<>();
        for (String n : new String[]{"getCollisionShape", "getShape", "getBlockSupportShape", "getOcclusionShape", "getInteractionShape"}) shapes.add(G.m(b + n, empty, zero));
        for (String n : new String[]{"isSolidRender", "propagatesSkylightDown", "getLightBlock", "isCollisionShapeFullBlock", "getDestroySpeed", "isSuffocating", "isRedstoneConductor", "emissiveRendering"})
            facts.add(G.m(b + n, empty, zero));
        for (String n : new String[]{"getLightEmission", "canOcclude", "useShapeForLightOcclusion", "isRandomlyTicking", "requiresCorrectToolForDrops", "getFluidState", "getRenderShape", "hasLargeCollisionShape", "isAir", "isSignalSource", "hasAnalogOutputSignal", "getPistonPushReaction"})
            own.add(G.m(b + n));
        Method sturdy = G.m(b + "isFaceSturdy", empty, zero, sides[0], supports[0]), boxes = G.m("VoxelShape.toAabbs");
        Method properties = G.m("StateHolder.getProperties"), values = G.m("Property.getPossibleValues"), value = G.m("StateHolder.getValues"), id = G.m("Block.getId", probe);
        Method set = null;
        for (Method m : G.c("StateHolder").getDeclaredMethods()) if (m.getParameterCount() == 2 && m.getParameterTypes()[1] == Comparable.class && m.getName().equals(G.name("StateHolder.setValue"))) (set = m).setAccessible(true);
        Map<Object, Long> seen = new IdentityHashMap<>();
        for (Object state : all(registry)) {
            Deep.Hash shape = new Deep.Hash(), fact = new Deep.Hash(), next = new Deep.Hash();
            for (Method m : shapes) shape.add(attempt(() -> {
                Object s = m.invoke(state, empty, zero);
                Long known = seen.get(s);
                if (known == null) {
                    Deep.Hash hash = new Deep.Hash();
                    for (Object box : (List<?>) boxes.invoke(s)) for (Field f : G.c("AABB").getDeclaredFields())
                        if (f.getType() == double.class && !Modifier.isStatic(f.getModifiers())) { f.setAccessible(true); hash.add(Double.doubleToRawLongBits(f.getDouble(box))); }
                    seen.put(s, known = hash.h);
                }
                return known;
            }));
            for (Method m : facts) fact.add(attempt(() -> Deep.text(String.valueOf(m.invoke(state, empty, zero)))));
            for (Method m : own) fact.add(attempt(() -> Deep.text(Deep.clean(String.valueOf(m.invoke(state))).replaceAll("@[0-9a-f]+", ""))));
            for (Object side : sides) for (Object support : supports) fact.add(attempt(() -> (boolean) sturdy.invoke(state, empty, zero, side, support) ? 1L : 0L));
            int turns = 0;
            // The order of the properties can hang on where Java put the objects, so it stands for itself.
            List<String> around = new ArrayList<>();
            for (Object property : (Collection<?>) properties.invoke(state)) for (Object v : (Collection<?>) values.invoke(property)) {
                around.add(property + " " + id.invoke(null, set.invoke(state, property, v)));
                turns++;
            }
            Deep.Hash order = new Deep.Hash();
            order.add(around + " " + value.invoke(state));
            Collections.sort(around);
            next.add(String.valueOf(around));
            line(String.valueOf(state), id.invoke(null, state) + " " + shape + " " + fact + " " + next + " " + turns + " " + order);
        }
    }

    private static long attempt(Callable<Long> work) {
        try { return work.call(); }
        catch (Throwable t) { return Deep.text("" + (t instanceof InvocationTargetException ? t.getCause().getClass() : t.getClass())); }
    }

    // Pictures in graphics memory.

    private Class<?> gl;
    private Object gl(String name, Object... args) throws Exception {
        if (gl == null) gl = Class.forName("org.lwjgl.opengl.GL11", true, G.loader);
        return gl(gl, name, args);
    }
    private static Object gl(Class<?> owner, String name, Object... args) throws Exception {
        search: for (Method m : owner.getMethods()) {
            Class<?>[] types = m.getParameterTypes();
            if (!m.getName().equals(name) || types.length != args.length) continue;
            for (int i = 0; i < args.length; i++) if (!(types[i] == int.class ? args[i] instanceof Integer : types[i].isInstance(args[i]))) continue search;
            return m.invoke(null, args);
        }
        throw new NoSuchMethodException(name);
    }

    private static final int TEXTURE = 0x0DE1;
    private void packing() throws Exception { gl("glPixelStorei", 0x0D05, 4); gl("glPixelStorei", 0x0D02, 0); gl("glPixelStorei", 0x0D03, 0); gl("glPixelStorei", 0x0D04, 0); }

    /** One level of the bound texture, or null. */
    private int[] level(int level, int[] size) throws Exception {
        size[0] = (int) gl("glGetTexLevelParameteri", TEXTURE, level, 0x1000);
        size[1] = (int) gl("glGetTexLevelParameteri", TEXTURE, level, 0x1001);
        if (size[0] <= 0 || size[1] <= 0) return null;
        ByteBuffer buffer = ByteBuffer.allocateDirect(size[0] * size[1] * 4).order(ByteOrder.nativeOrder());
        packing();
        gl("glGetTexImage", TEXTURE, level, 0x1908, 0x1401, buffer);
        int[] pixels = new int[size[0] * size[1]];
        buffer.asIntBuffer().get(pixels);
        return pixels;
    }

    private <T> T bound(Object texture, Work<T> work) throws Exception {
        return on(game, () -> {
            int before = (int) gl("glGetInteger", 0x8069);
            gl("glBindTexture", TEXTURE, (int) G.call(texture, "AbstractTexture.getId"));
            try { return work.run(); }
            finally { gl("glBindTexture", TEXTURE, before); }
        });
    }

    private Map<?, ?> byPath() throws Exception { return (Map<?, ?>) G.get(G.call(game, "Minecraft.getTextureManager"), "TextureManager.byPath"); }

    private Map<Object, Object> images() throws Exception {
        Map<Object, Object> atlases = new TreeMap<>(Comparator.comparing(String::valueOf));
        for (Map.Entry<?, ?> e : byPath().entrySet()) if (G.is(e.getValue(), "TextureAtlas")) atlases.put(e.getKey(), e.getValue());
        return atlases;
    }

    private void atlases() throws Exception {
        for (Map.Entry<Object, Object> e : images().entrySet()) {
            Object atlas = e.getValue();
            List<int[]> levels = new ArrayList<>(), sizes = new ArrayList<>();
            bound(atlas, () -> {
                for (int n = 0; n < 5; n++) {
                    int[] size = new int[2], pixels = level(n, size);
                    if (pixels == null) break;
                    levels.add(pixels);
                    sizes.add(size);
                }
                return null;
            });
            line(e.getKey() + " size", sizes.stream().map(Arrays::toString).collect(Collectors.joining(" ")));
            Map<?, ?> sprites = (Map<?, ?>) G.get(atlas, "TextureAtlas.texturesByName");
            for (Map.Entry<?, ?> s : sprites.entrySet()) {
                Object sprite = s.getValue(), contents = G.has("SpriteContents") ? G.get(sprite, "TextureAtlasSprite.contents") : null;
                int w = ((Number) (contents == null ? G.call(sprite, "TextureAtlasSprite.getWidth") : G.get(contents, "SpriteContents.width"))).intValue();
                int h = ((Number) (contents == null ? G.call(sprite, "TextureAtlasSprite.getHeight") : G.get(contents, "SpriteContents.height"))).intValue();
                int x = (int) G.get(sprite, "TextureAtlasSprite.x"), y = (int) G.get(sprite, "TextureAtlasSprite.y");
                Object[] mips = (Object[]) (contents == null ? G.get(sprite, "TextureAtlasSprite.mainImage") : G.get(contents, "SpriteContents.byMipLevel"));
                boolean moves = contents != null ? G.get(contents, "SpriteContents.animatedTexture") != null
                    : G.has("TextureAtlasSprite.animatedTexture") ? G.get(sprite, "TextureAtlasSprite.animatedTexture") != null : (boolean) G.call(sprite, "TextureAtlasSprite.isAnimation");
                Deep.Hash source = new Deep.Hash(), drawn = new Deep.Hash();
                for (Object mip : mips) source.add(deep.image(mip));
                for (int n = 0; n < levels.size() && n < mips.length; n++)
                    for (int row = y >> n; row < y + h >> n; row++) for (int column = x >> n; column < x + w >> n; column++) drawn.add(levels.get(n)[row * sizes.get(n)[0] + column]);
                line(e.getKey() + " " + s.getKey(), x + "," + y + " " + w + "x" + h + " " + source + " " + (moves ? "moves" : drawn) + " " + G.get(sprite, "TextureAtlasSprite.u0") + " " + G.get(sprite, "TextureAtlasSprite.v1"));
            }
            line(e.getKey() + " count", sprites.size());
        }
    }

    private void textures() throws Exception {
        for (Map.Entry<?, ?> e : new ArrayList<>(byPath().entrySet())) {
            if (G.is(e.getValue(), "TextureAtlas")) continue;
            line(String.valueOf(e.getKey()), bound(e.getValue(), () -> {
                int[] size = new int[2], pixels = level(0, size);
                return size[0] + "x" + size[1] + " " + (pixels == null ? "" : new Deep.Hash().add(pixels));
            }));
        }
    }

    // Models.

    private final Map<Object, Long> quadHashes = new IdentityHashMap<>();

    private long quad(Object quad) throws Exception {
        Long found = quadHashes.get(quad);
        if (found != null) return found;
        Object sprite = G.get(quad, "BakedQuad.sprite");
        long h = new Deep.Hash().add((int[]) G.get(quad, "BakedQuad.vertices")).add((int) G.get(quad, "BakedQuad.tintIndex")).add(String.valueOf(G.get(quad, "BakedQuad.direction")))
            .add(sprite == null ? "" : Deep.sprite(sprite)).add((boolean) G.get(quad, "BakedQuad.shade") ? 1 : 0).h;
        quadHashes.put(quad, h);
        return h;
    }

    private Object random(long seed) throws Exception { return G.has("RandomSource") ? G.call(null, "RandomSource.create", seed) : new Random(seed); }

    private int faces;
    private long loose;
    private String shape(Object model, Object state) {
        long exact = attempt(() -> faces(model, state));
        return Long.toHexString(exact) + " " + Long.toHexString(loose);
    }

    /** One line for each face of a few things. */
    private void detail() throws Exception {
        Object items = G.call(G.call(game, "Minecraft.getItemRenderer"), "ItemRenderer.getItemModelShaper");
        for (Object item : all(registry("item"))) {
            String name = deep.names.get(item);
            if (!name.matches("minecraft:item/minecraft:(oak_sapling|stick|diamond_sword|stone|apple|glass_pane)")) continue;
            Object model = G.call(items, "ItemModelShaper.getItemModel", item);
            for (int side = 0; side <= sides.length; side++) {
                int n = 0;
                for (Object quad : (List<?>) quads.invoke(model, null, side == sides.length ? null : sides[side], random(42))) {
                    StringBuilder text = new StringBuilder();
                    int[] data = (int[]) G.get(quad, "BakedQuad.vertices");
                    for (int i = 0; i < data.length; i++) text.append(i % (data.length / 4) == 0 ? " | " : " ").append(i % (data.length / 4) < 3 || i % (data.length / 4) == 4 || i % (data.length / 4) == 5 ? "" + Float.intBitsToFloat(data[i]) : Integer.toHexString(data[i]));
                    line(name + " " + side + " " + n++, G.get(quad, "BakedQuad.direction") + " " + G.get(quad, "BakedQuad.tintIndex") + " " + Deep.sprite(G.get(quad, "BakedQuad.sprite")) + text);
                }
            }
        }
    }

    private long faces(Object model, Object state) throws Exception {
        if (quads == null) quads = G.m("BakedModel.getQuads", state, sides[0], random(0));
        Deep.Hash hash = new Deep.Hash();
        long sum = 0;
        boolean varies = G.is(model, "WeightedBakedModel") || !model.getClass().getName().contains("Simple");
        for (int seed = 0; seed < (varies ? 12 : 1); seed++) for (int side = 0; side <= sides.length; side++) {
            List<?> all = (List<?>) quads.invoke(model, state, side == sides.length ? null : sides[side], random(seed * 7919L + 42));
            hash.add(all.size());
            for (Object quad : all) { hash.add(quad(quad)); sum += quad(quad) * (side + 1); }
            faces += all.size();
        }
        loose = sum;
        return hash.h;
    }

    private final Map<Object, Long> plain = new IdentityHashMap<>();
    private long looks(Object model) throws Exception {
        Long found = plain.get(model);
        if (found != null) return found;
        plain.put(model, 7L);
        Deep.Hash hash = new Deep.Hash();
        for (String n : new String[]{"useAmbientOcclusion", "isGui3d", "usesBlockLight", "isCustomRenderer"}) hash.add(attempt(() -> (boolean) G.call(model, "BakedModel." + n) ? 1L : 0L));
        hash.add(attempt(() -> Deep.text(Deep.sprite(G.call(model, "BakedModel.getParticleIcon")))));
        Object transforms = G.call(model, "BakedModel.getTransforms");
        for (String n : new String[]{"thirdPersonLeftHand", "thirdPersonRightHand", "firstPersonLeftHand", "firstPersonRightHand", "head", "gui", "ground", "fixed"}) {
            Object one = G.get(transforms, "ItemTransforms." + n);
            for (String part : new String[]{"rotation", "translation", "scale"}) hash.add(deep.of(G.get(one, "ItemTransform." + part)));
        }
        Object overrides = G.call(model, "BakedModel.getOverrides");
        hash.add(Deep.clean(overrides.getClass().getName()));
        if (G.has("ItemOverrides.overrideModels")) {
            for (Object one : (List<?>) G.get(overrides, "ItemOverrides.overrideModels")) hash.add(one == null ? 0 : looks(one)).add(one == null ? 0 : faces(one, null));
            hash.add(deep.of(G.get(overrides, "ItemOverrides.overrides")));
        } else {
            hash.add(deep.of(G.get(overrides, "ItemOverrides.properties")));
            for (Object one : (Object[]) G.get(overrides, "ItemOverrides.overrides")) {
                for (Object matcher : (Object[]) G.get(one, "ItemOverrides$BakedOverride.matchers")) hash.add((int) G.get(matcher, "ItemOverrides$PropertyMatcher.index")).add(Float.floatToIntBits((float) G.get(matcher, "ItemOverrides$PropertyMatcher.value")));
                Object target = G.get(one, "ItemOverrides$BakedOverride.model");
                hash.add(target == null ? 0 : looks(target)).add(target == null ? 0 : faces(target, null));
            }
        }
        plain.put(model, hash.h);
        return hash.h;
    }

    private void models() throws Exception {
        Object manager = G.call(game, "Minecraft.getModelManager"), shaper = G.call(manager, "ModelManager.getBlockModelShaper"), missing = G.get(manager, "ModelManager.missingModel");
        int lost = 0, count = 0;
        faces = 0;
        for (Object state : all(G.get(null, "Block.BLOCK_STATE_REGISTRY"))) {
            Object model = G.call(shaper, "BlockModelShaper.getBlockModel", state);
            if (model == missing) lost++;
            count++;
            line("state " + state, Deep.clean(model.getClass().getName()) + " " + shape(model, state) + " " + Long.toHexString(attempt(() -> looks(model))));
        }
        line("states", count + " faces " + faces + " missing " + lost);
        Object items = G.call(G.call(game, "Minecraft.getItemRenderer"), "ItemRenderer.getItemModelShaper");
        faces = count = lost = 0;
        for (Object item : all(registry("item"))) {
            Object model = G.call(items, "ItemModelShaper.getItemModel", item);
            if (model == null) { line("item " + deep.names.get(item), "none"); continue; }
            if (model == missing) lost++;
            count++;
            line("item " + deep.names.get(item), Deep.clean(model.getClass().getName()) + " " + shape(model, null) + " " + Long.toHexString(attempt(() -> looks(model))));
        }
        line("items", count + " faces " + faces + " missing " + lost);
        Map<?, ?> baked = (Map<?, ?>) G.get(manager, "ModelManager.bakedRegistry");
        for (Map.Entry<?, ?> e : baked.entrySet()) line("model " + e.getKey(), shape(e.getValue(), null) + " " + Long.toHexString(attempt(() -> looks(e.getValue()))));
        line("models", baked.size());
    }

    private Object registry(String wanted) throws Exception {
        for (Object registry : all(builtin())) if (String.valueOf(G.call(builtin(), "Registry.getKey", registry)).equals("minecraft:" + wanted)) return registry;
        throw new NoSuchElementException(wanted);
    }

    private void sounds() throws Exception {
        Map<?, ?> all = (Map<?, ?>) G.get(G.call(game, "Minecraft.getSoundManager"), "SoundManager.registry");
        for (Map.Entry<?, ?> e : all.entrySet()) line(String.valueOf(e.getKey()), ((List<?>) G.get(e.getValue(), "WeighedSoundEvents.list")).size() + " " + Long.toHexString(deep.of(e.getValue())));
        line("count", all.size());
        for (Map.Entry<?, ?> e : all.entrySet()) if (String.valueOf(e.getKey()).equals("minecraft:music.creative"))
            try (PrintWriter trace = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(Look.out + ".trace-music.txt.gz")), "UTF-8"))) { deep.traced(e.getValue(), trace); }
        if (G.has("SoundManager.soundCache")) {
            Map<?, ?> files = (Map<?, ?>) G.get(G.call(game, "Minecraft.getSoundManager"), "SoundManager.soundCache");
            line("files", files.size());
            for (Object key : files.keySet()) line("file " + key, 1);
        }
    }

    private void language() throws Exception {
        Object language = G.call(null, "Language.getInstance");
        Map<?, ?> all = (Map<?, ?>) (G.is(language, "ClientLanguage") ? G.get(language, "ClientLanguage.storage") : Collections.emptyMap());
        for (Map.Entry<?, ?> e : all.entrySet()) line(String.valueOf(e.getKey()), Long.toHexString(Deep.text(String.valueOf(e.getValue()))));
        line("count", all.size() + " " + language.getClass().getName());
        Object languages = G.call(G.call(game, "Minecraft.getLanguageManager"), "LanguageManager.getLanguages");
        line("languages", languages instanceof Map ? ((Map<?, ?>) languages).size() + " " + ((Map<?, ?>) languages).keySet() : ((Collection<?>) languages).size());
    }

    private void fonts() throws Exception {
        Map<?, ?> sets = (Map<?, ?>) G.get(G.get(game, "Minecraft.fontManager"), "FontManager.fontSets");
        String field = G.has("FontSet.allProviders") ? "FontSet.allProviders" : "FontSet.providers";
        for (Map.Entry<?, ?> e : sets.entrySet()) {
            int n = 0;
            for (Object entry : (List<?>) G.get(e.getValue(), field)) {
                Object provider = entry;
                if (!G.is(entry, "GlyphProvider")) for (Field f : entry.getClass().getDeclaredFields()) {
                    f.setAccessible(true);
                    if (!Modifier.isStatic(f.getModifiers()) && G.is(f.get(entry), "GlyphProvider")) provider = f.get(entry);
                }
                Set<?> supported = (Set<?>) G.call(provider, "GlyphProvider.getSupportedGlyphs");
                List<Integer> points = supported.stream().map(v -> ((Number) v).intValue()).sorted().collect(Collectors.toList());
                Deep.Hash page = new Deep.Hash();
                int current = -1, count = 0;
                String key = e.getKey() + " " + n++ + " " + Deep.clean(provider.getClass().getName());
                for (int point : points) {
                    if (point >> 8 != current) {
                        if (count > 0) line(key + " " + Integer.toHexString(current), count + " " + page);
                        current = point >> 8;
                        count = 0;
                        page = new Deep.Hash();
                    }
                    Object glyph = G.call(provider, "GlyphProvider.getGlyph", point);
                    if (glyph == null) continue;
                    page.add(point).add(Float.floatToIntBits((float) advance(glyph))).add(glyph(glyph));
                    count++;
                }
                if (count > 0) line(key + " " + Integer.toHexString(current), count + " " + page);
                line(key, points.size());
            }
        }
    }

    private static float advance(Object glyph) throws Exception { return (float) G.call(glyph, "GlyphInfo.getAdvance", false); }

    /** Every number of a glyph and the picture or the bits that it is drawn from. A provider that a glyph points to counts by its type alone. */
    private long glyph(Object glyph) throws Exception {
        Deep.Hash hash = new Deep.Hash();
        for (Class<?> type = glyph.getClass(); type != Object.class; type = type.getSuperclass()) for (Field f : type.getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers())) continue;
            f.setAccessible(true);
            Object v = f.get(glyph);
            if (v instanceof Number || v instanceof Boolean) hash.add(v.toString());
            else if (G.is(v, "NativeImage")) hash.add(deep.image(v));
            else if (v != null && !G.is(v, "GlyphProvider") && !v.getClass().getName().startsWith("java.") && !v.getClass().getName().contains("Lambda") && !v.getClass().getName().contains("$axial$")) hash.add(deep.of(v));
        }
        return hash.h;
    }

    private void shaders() throws Exception {
        if (!G.has("ShaderInstance")) { line("none", 0); return; }
        Class<?> gl20 = Class.forName("org.lwjgl.opengl.GL20", true, G.loader);
        Map<?, ?> all = (Map<?, ?>) G.get(G.get(game, "Minecraft.gameRenderer"), "GameRenderer.shaders");
        for (Map.Entry<?, ?> e : all.entrySet()) line(String.valueOf(e.getKey()), on(game, () -> {
            int program = (int) G.get(e.getValue(), "ShaderInstance.programId");
            StringBuilder text = new StringBuilder("linked " + gl(gl20, "glGetProgrami", program, 0x8B82) + " uniforms " + gl(gl20, "glGetProgrami", program, 0x8B86) + " attributes " + gl(gl20, "glGetProgrami", program, 0x8B89));
            int[] count = new int[1], shaders = new int[8];
            gl(gl20, "glGetAttachedShaders", program, count, shaders);
            List<String> sources = new ArrayList<>();
            for (int i = 0; i < count[0]; i++) sources.add(gl(gl20, "glGetShaderi", shaders[i], 0x8B4F) + ":" + Long.toHexString(Deep.text((String) gl(gl20, "glGetShaderSource", shaders[i]))));
            Collections.sort(sources);
            return text + " " + sources;
        }));
        line("count", all.size());
    }

    private void things() throws Exception {
        Object particles = G.get(game, "Minecraft.particleEngine");
        for (String n : new String[]{"spriteSets", "providers"}) {
            Map<?, ?> all = (Map<?, ?>) G.get(particles, "ParticleEngine." + n);
            for (Map.Entry<?, ?> e : all.entrySet()) line(n + " " + e.getKey(), n.equals("providers") ? Deep.clean(e.getValue().getClass().getName()) : Long.toHexString(deep.of(e.getValue())));
            line(n + " count", all.size());
        }
        if (G.has("EntityModelSet")) {
            Map<?, ?> roots = (Map<?, ?>) G.get(G.call(game, "Minecraft.getEntityModels"), "EntityModelSet.roots");
            for (Map.Entry<?, ?> e : roots.entrySet()) line("body " + e.getKey(), Long.toHexString(deep.of(e.getValue())));
        }
        Object entities = G.call(game, "Minecraft.getEntityRenderDispatcher");
        for (Map.Entry<?, ?> e : ((Map<?, ?>) G.get(entities, "EntityRenderDispatcher.renderers")).entrySet()) line("entity " + deep.names.get(e.getKey()), Deep.clean(e.getValue().getClass().getName()));
        Object blocks = G.has("Minecraft.getBlockEntityRenderDispatcher") ? G.call(game, "Minecraft.getBlockEntityRenderDispatcher") : null;
        if (blocks != null) for (Map.Entry<?, ?> e : ((Map<?, ?>) G.get(blocks, "BlockEntityRenderDispatcher.renderers")).entrySet()) line("block entity " + deep.names.get(e.getKey()), Deep.clean(e.getValue().getClass().getName()));
        List<?> splashes = (List<?>) G.get(G.get(game, "Minecraft.splashManager"), "SplashManager.splashes");
        line("splashes", splashes.size() + " " + Long.toHexString(deep.of(splashes)));
        line("sound", G.get(G.get(G.call(game, "Minecraft.getSoundManager"), "SoundManager.soundEngine"), "SoundEngine.loaded"));
        for (Map.Entry<?, ?> e : ((Map<?, ?>) G.get(null, "KeyMapping.ALL")).entrySet()) line("key " + e.getKey(), Long.toHexString(deep.of(e.getValue())));
    }

    /** The members of every class of the game that a normal start loads. A change by a mod that one start lacks shows here. */
    private void classes() throws Exception {
        File list = new File(Look.plan.getProperty("loaded"));
        if (!list.exists()) return;
        for (String name : java.nio.file.Files.readAllLines(list.toPath())) {
            try {
                Class<?> type = Class.forName(name, false, G.loader);
                List<String> members = new ArrayList<>();
                for (Method m : type.getDeclaredMethods()) if (!m.getName().contains("axial$") && !m.getName().contains("lambda$")) members.add(plain(m.getName()) + Arrays.toString(m.getParameterTypes()) + m.getReturnType());
                for (Field f : type.getDeclaredFields()) if (!f.getName().contains("axial$")) members.add(plain(f.getName()) + f.getType());
                for (Class<?> i : type.getInterfaces()) members.add(i.getName());
                Collections.sort(members);
                line(name, members.size() + " " + String.join(";", members).replace("class ", "").replace("interface ", ""));
            } catch (Throwable absent) { line(name, "unreadable " + absent.getClass().getName()); }
        }
    }

    private static String plain(String name) { return name.replaceAll("\\$[a-z]{3}[0-9]{3}|[$_][0-9a-f]{6,}", ""); }

    /** Every file that the game finds, in which pack, and what it holds. */
    private void resources(Object manager, String... folders) throws Exception {
        Predicate<Object> any = v -> true;
        boolean maps = G.has("ResourceManager.listResourceStacks");
        byte[] buffer = new byte[1 << 16];
        for (String folder : folders) {
            Deep.Hash order = new Deep.Hash();
            int count = 0;
            Object found;
            try { found = G.call(manager, "ResourceManager.listResources", folder, any); }
            catch (Exception none) { line(folder, "none " + none.getClass().getName()); continue; }
            for (Object key : maps ? ((Map<?, ?>) found).keySet() : (Collection<?>) found) {
                order.add(key.toString());
                count++;
                StringBuilder text = new StringBuilder();
                List<Object> files;
                try {
                    files = new ArrayList<>((List<?>) (maps ? G.call(manager, "ResourceManager.getResourceStack", key) : G.call(manager, "ResourceManager.getResources", key)));
                    files.add(maps ? ((Map<?, ?>) found).get(key) : G.call(manager, G.has("ResourceProvider") ? "ResourceProvider.getResource" : "ResourceManager.getResource", key));
                } catch (IOException none) { line(folder + " " + key, "folder"); continue; }
                for (Object file : files) {
                    CRC32 sum = new CRC32();
                    long size = 0;
                    // The older lists hold folders too.
                    try (InputStream in = (InputStream) (maps ? G.call(file, "Resource.open") : G.call(file, "Resource.getInputStream"))) {
                        for (int n; (n = in.read(buffer)) > 0; size += n) sum.update(buffer, 0, n);
                    } catch (IOException folder_) { size = -1; }
                    text.append(maps ? G.call(file, "Resource.sourcePackId") : G.call(file, "Resource.getSourceName")).append(':').append(size).append(':').append(Long.toHexString(sum.getValue())).append(' ');
                }
                line(folder + " " + key, text.toString().trim());
            }
            line(folder + " order", order);
            line(folder + " count", count);
        }
        line("names", new TreeSet<>(((Set<?>) G.call(manager, "ResourceManager.getNamespaces"))));
        try (Stream<?> packs = (Stream<?>) G.call(manager, "ResourceManager.listPacks")) {
            line("packs", packs.map(p -> { try { return String.valueOf(G.any(p, "PackResources.packId", "PackResources.getName")); } catch (Exception e) { return e.toString(); } }).collect(Collectors.toList()));
        }
    }

    // What the server made of its files.

    private void server_() throws Exception {
        Object server = server(), access = G.call(server, "MinecraftServer.registryAccess");
        part("recipes", () -> {
            Collection<?> all = (Collection<?>) G.call(G.call(server, "MinecraftServer.getRecipeManager"), "RecipeManager.getRecipes");
            for (Object recipe : all) {
                boolean held = G.is(recipe, "RecipeHolder");
                line(String.valueOf(held ? G.call(recipe, "RecipeHolder.id") : G.call(recipe, "Recipe.getId")), Long.toHexString(deep.of(held ? G.call(recipe, "RecipeHolder.value") : recipe)));
            }
            line("count", all.size());
        });
        part("tags", () -> {
            if (G.has("MinecraftServer.getTags")) {
                Object tags = G.call(server, "MinecraftServer.getTags");
                for (String kind : new String[]{"getBlocks", "getItems", "getFluids", "getEntityTypes"})
                    for (Map.Entry<?, ?> e : ((Map<?, ?>) G.call(G.call(tags, "TagContainer." + kind), "TagCollection.getAllTags")).entrySet()) {
                        List<String> names = new ArrayList<>();
                        for (Object v : (List<?>) G.call(e.getValue(), "Tag.getValues")) names.add(deep.names.get(v));
                        line(kind + " " + e.getKey(), names);
                    }
                return;
            }
            for (Object entry : ((Stream<?>) G.call(access, "RegistryAccess.registries")).collect(Collectors.toList())) {
                Object registry = G.call(entry, "RegistryAccess$RegistryEntry.value");
                for (Object pair : ((Stream<?>) G.call(registry, "Registry.getTags")).collect(Collectors.toList())) {
                    Object set = pair.getClass().getMethod("getSecond").invoke(pair);
                    List<String> names = new ArrayList<>();
                    for (Object holder : (List<?>) G.call(set, "HolderSet$Named.contents")) names.add(((Optional<?>) G.call(holder, "Holder.unwrapKey")).map(String::valueOf).orElse("?"));
                    line(String.valueOf(pair.getClass().getMethod("getFirst").invoke(pair)), names);
                }
            }
        });
        part("dynamic", () -> {
            Collection<?> registries = G.has("RegistryAccess.registries") ? ((Stream<?>) G.call(access, "RegistryAccess.registries")).map(e -> { try { return G.call(e, "RegistryAccess$RegistryEntry.value"); } catch (Exception x) { throw new RuntimeException(x); } }).collect(Collectors.toList())
                : ((Map<?, ?>) G.get(access, "RegistryAccess$RegistryHolder.registries")).values();
            for (Object registry : registries) {
                String name = String.valueOf(G.call(registry, "Registry.key"));
                int count = 0;
                for (Object value : all(registry)) {
                    count++;
                    Object key = G.call(registry, "Registry.getKey", value);
                    if (!deep.names.containsKey(value)) line(name + " " + key, G.call(registry, "Registry.getId", value) + " " + Long.toHexString(attempt(() -> deep.of(value))));
                }
                line(name + " count", count);
            }
        });
        part("loot", () -> {
            Map<?, ?> all;
            if (G.has("MinecraftServer.getLootTables")) all = (Map<?, ?>) G.get(G.call(server, "MinecraftServer.getLootTables"), "LootTables.tables");
            else if (G.has("MinecraftServer.getLootData")) all = (Map<?, ?>) G.get(G.call(server, "MinecraftServer.getLootData"), "LootDataManager.elements");
            else {
                Map<Object, Object> found = new HashMap<>();
                for (Object entry : ((Stream<?>) G.call(G.call(G.call(server, "MinecraftServer.reloadableRegistries"), "ReloadableServerRegistries$Holder.get"), "RegistryAccess.registries")).collect(Collectors.toList())) {
                    Object registry = G.call(entry, "RegistryAccess$RegistryEntry.value");
                    if (String.valueOf(G.call(registry, "Registry.key")).contains("loot_table")) for (Object value : all(registry)) found.put(G.call(registry, "Registry.getKey", value), value);
                }
                all = found;
            }
            for (Map.Entry<?, ?> e : all.entrySet()) line(String.valueOf(e.getKey()), Long.toHexString(attempt(() -> deep.of(e.getValue()))));
            line("count", all.size());
            for (Map.Entry<?, ?> e : all.entrySet()) if (String.valueOf(e.getKey()).matches(".*(blocks/bee_nest|apple_pie|brown_mushroom_colony)")) {
                try (PrintWriter trace = new PrintWriter(new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(Look.out + ".trace-" + String.valueOf(e.getKey()).replaceAll("[^a-z_]", "-") + ".txt.gz")), "UTF-8"))) { deep.traced(e.getValue(), trace); }
            }
        });
        part("commands", () -> commands(G.call(G.call(server, "MinecraftServer.getCommands"), "Commands.getDispatcher"), "getRoot", "", 0));
        part("advancements", () -> line("count", ((Collection<?>) G.call(G.call(server, "MinecraftServer.getAdvancements"), "ServerAdvancementManager.getAllAdvancements")).size()));
        Object manager = G.any(server, "MinecraftServer.getResourceManager", "MinecraftServer.resources");
        if (G.is(manager, "ServerResources")) manager = G.call(manager, "ServerResources.getResourceManager");
        Object data = manager;
        part("data", () -> resources(data, "recipes", "recipe", "loot_tables", "loot_table", "tags", "advancements", "advancement", "structures", "structure", "worldgen", "dimension", "dimension_type", "damage_type",
            "functions", "function", "item_modifiers", "predicates", "chat_type", "trim_pattern", "trim_material", "banner_pattern", "enchantment", "painting_variant", "wolf_variant", "jukebox_song", "forge", "neoforge", "data_maps", "loot_modifiers"));
    }

    private void commands(Object on, String how, String path, int depth) throws Exception {
        Object node = how == null ? on : on.getClass().getMethod(how).invoke(on);
        if (depth > 12) return;
        for (Object child : (Collection<?>) node.getClass().getMethod("getChildren").invoke(node)) {
            String next = path + " " + child.getClass().getMethod("getUsageText").invoke(child);
            Object redirect = child.getClass().getMethod("getRedirect").invoke(child), runs = child.getClass().getMethod("getCommand").invoke(child);
            line(next, child.getClass().getSimpleName() + " " + (runs != null) + " " + (redirect != null));
            commands(child, null, next, depth + 1);
        }
    }

    // Pictures.

    private double[] spot;
    private void fly(double x, double y, double z, float yaw, float pitch) throws Exception {
        spot = new double[]{x, y, z, yaw, pitch};
        command("tp @a " + x + " " + y + " " + z + " " + yaw + " " + pitch);
        on(game, () -> { place(x, y, z, yaw, pitch); return null; });
        settle(x, y, z, yaw, pitch);
        // Water shows its faces in the order for the place where the camera was when they were sorted. Here everything is sorted from the same place.
        on(game, () -> { G.call(G.get(game, "Minecraft.levelRenderer"), "LevelRenderer.allChanged"); return null; });
        settle(x, y, z, yaw, pitch);
    }

    private void settle(double x, double y, double z, float yaw, float pitch) throws Exception {
        Method drawn = G.m(G.has("LevelRenderer.hasRenderedAllSections") ? "LevelRenderer.hasRenderedAllSections" : "LevelRenderer.hasRenderedAllChunks");
        Object renderer = G.get(game, "Minecraft.levelRenderer"), chunks = G.call(G.get(game, "Minecraft.level"), "ClientLevel.getChunkSource");
        int calm = 0, before = -1;
        for (int i = 0; i < 1200 && calm < 12; i++) {
            Thread.sleep(200);
            int loaded = (int) G.call(chunks, "ClientChunkCache.getLoadedChunksCount");
            boolean done = on(game, () -> { place(x, y, z, yaw, pitch); return (boolean) drawn.invoke(renderer); });
            calm = done && loaded == before && loaded > 200 ? calm + 1 : 0;
            before = loaded;
        }
        Look.say("spot " + Arrays.toString(spot) + " chunks " + before + " calm " + calm);
    }

    /** Animations start over, lights stop flickering, and one frame is drawn outside of the usual turn. */
    private void picture(String name) throws Exception {
        long first = 0;
        for (int copy = 0; copy < 2; copy++) {
            byte[][] shot = {null};
            int[] size = new int[2];
            on(game, () -> {
                Object player = G.get(game, "Minecraft.player"), renderer = G.get(game, "Minecraft.gameRenderer"), light = G.get(renderer, "GameRenderer.lightTexture"), target = G.call(game, "Minecraft.getMainRenderTarget");
                G.call(player, "Entity.moveTo", spot[0], spot[1], spot[2], (float) spot[3], (float) spot[4]);
                G.f("Options.hideGui").setBoolean(G.get(game, "Minecraft.options"), true);
                still();
                // Portals, banners and beams move with the time of the world.
                G.call(G.get(game, "Minecraft.level"), "ClientLevel.setGameTime", 6000L);
                G.f("LightTexture.blockLightRedFlicker").setFloat(light, 0);
                G.f("LightTexture.updateLightTexture").setBoolean(light, true);
                G.call(target, "RenderTarget.bindWrite", true);
                gl("glClear", 0x4100);
                if (G.has("DeltaTracker")) G.call(renderer, "GameRenderer.render", G.get(null, "DeltaTracker.ONE"), true);
                else G.call(renderer, "GameRenderer.render", 1f, System.nanoTime(), true);
                size[0] = G.f("RenderTarget.width").getInt(target);
                size[1] = G.f("RenderTarget.height").getInt(target);
                G.call(target, "RenderTarget.bindWrite", true);
                packing();
                ByteBuffer pixels = ByteBuffer.allocateDirect(size[0] * size[1] * 4).order(ByteOrder.nativeOrder());
                gl("glReadPixels", 0, 0, size[0], size[1], 0x1908, 0x1401, pixels);
                shot[0] = new byte[pixels.capacity()];
                pixels.get(shot[0]);
                return null;
            });
            long hash = new Deep.Hash().add(shot[0]).h;
            if (hash != first) png(new File(Look.out + "." + name + "." + copy + ".png"), shot[0], size[0], size[1]);
            first = hash;
            Look.say("picture " + name + " " + copy + " " + size[0] + "x" + size[1] + " " + Long.toHexString(hash));
            Thread.sleep(700);
        }
    }

    private void still() throws Exception {
        for (Object atlas : images().values()) {
            for (Object ticker : (List<?>) G.get(atlas, "TextureAtlas.animatedTextures")) {
                Object inner = ticker;
                if (!G.is(ticker, "SpriteContents$Ticker") && !G.is(ticker, "TextureAtlasSprite$AnimatedTexture") && !G.is(ticker, "TextureAtlasSprite"))
                    for (Field f : ticker.getClass().getDeclaredFields()) { f.setAccessible(true); if (G.is(f.get(ticker), "SpriteContents$Ticker")) inner = f.get(ticker); }
                String owner = G.is(inner, "SpriteContents$Ticker") ? "SpriteContents$Ticker" : G.is(inner, "TextureAtlasSprite$AnimatedTexture") ? "TextureAtlasSprite$AnimatedTexture" : G.is(inner, "TextureAtlasSprite") ? "TextureAtlasSprite" : null;
                if (owner == null) continue;
                G.f(owner + ".frame").setInt(inner, 0);
                G.f(owner + ".subFrame").setInt(inner, 0);
            }
            int before = (int) gl("glGetInteger", 0x8069);
            gl("glBindTexture", TEXTURE, (int) G.call(atlas, "AbstractTexture.getId"));
            for (Object sprite : ((Map<?, ?>) G.get(atlas, "TextureAtlas.texturesByName")).values()) G.call(sprite, "TextureAtlasSprite.uploadFirstFrame");
            gl("glBindTexture", TEXTURE, before);
        }
    }

    private static void png(File file, byte[] pixels, int w, int h) throws IOException {
        ByteArrayOutputStream raw = new ByteArrayOutputStream();
        try (DeflaterOutputStream packed = new DeflaterOutputStream(raw)) {
            byte[] row = new byte[1 + w * 3];
            for (int y = h - 1; y >= 0; y--) {
                for (int x = 0; x < w; x++) System.arraycopy(pixels, (y * w + x) * 4, row, 1 + x * 3, 3);
                packed.write(row);
            }
        }
        try (DataOutputStream out = new DataOutputStream(new BufferedOutputStream(new FileOutputStream(file)))) {
            out.writeLong(0x89504E470D0A1A0AL);
            ByteBuffer head = ByteBuffer.allocate(13).putInt(w).putInt(h).put((byte) 8).put((byte) 2);
            chunk(out, "IHDR", head.array());
            chunk(out, "IDAT", raw.toByteArray());
            chunk(out, "IEND", new byte[0]);
        }
    }
    private static void chunk(DataOutputStream out, String kind, byte[] data) throws IOException {
        CRC32 sum = new CRC32();
        sum.update(kind.getBytes("US-ASCII"));
        sum.update(data);
        out.writeInt(data.length);
        out.write(kind.getBytes("US-ASCII"));
        out.write(data);
        out.writeInt((int) sum.getValue());
    }
}
