package axial;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.lang.reflect.*;
import java.util.Map;

/** Recreate bundled cuboids, parent edges and texture graphs with the game's own builders. */
public final class ModelData {
    private static volatile ModelData bindings;
    private static volatile boolean unavailable;
    private final Constructor<?> model, builder, material;
    private final Cuboids cuboids;
    private final Method geometry, light, ambient, transforms, slots, parent;
    private final Method parse, values, target, value, sprite, translucent, reference, texture, build;

    ModelData(Class<?> type) throws ReflectiveOperationException {
        cuboids = new Cuboids(type);
        geometry = type.getMethod("geometry");
        light = type.getMethod("guiLight");
        ambient = type.getMethod("ambientOcclusion");
        transforms = type.getMethod("transforms");
        slots = type.getMethod("textureSlots");
        parent = type.getMethod("parent");
        Class<?> id = parent.getReturnType();
        model = type.getConstructor(geometry.getReturnType(), light.getReturnType(), ambient.getReturnType(),
            transforms.getReturnType(), slots.getReturnType(), id);
        parse = id.getMethod("parse", String.class);
        values = slots.getReturnType().getMethod("values");
        Class<?> data = Class.forName(slots.getReturnType().getName() + "$Builder");
        String owner = slots.getReturnType().getDeclaringClass().getName();
        target = Class.forName(owner + "$Reference").getMethod("target");
        value = Class.forName(owner + "$Value").getMethod("material");
        target.setAccessible(true);
        value.setAccessible(true);
        Class<?> paint = value.getReturnType();
        material = paint.getConstructor(id, boolean.class);
        sprite = paint.getMethod("sprite");
        translucent = paint.getMethod("forceTranslucent");
        builder = data.getConstructor();
        reference = data.getMethod("addReference", String.class, String.class);
        texture = data.getMethod("addTexture", String.class, paint);
        build = data.getMethod("build");
    }

    private static volatile Field supplier;

    private static synchronized void bind(Class<?> resource) throws ReflectiveOperationException {
        if (supplier != null) return;
        Field field = resource.getDeclaredField("streamSupplier");
        field.setAccessible(true);
        bindings = new ModelData(Class.forName("net.minecraft.client.resources.model.cuboid.CuboidModel"));
        supplier = field;
    }

    // Only a bundled miss carries a capture key through the game's reader scope.
    private static final class Input extends FilterReader {
        final Preparation.Key key;
        final long start;

        Input(Reader source, Preparation.Key key, long start) {
            super(source);
            this.key = key;
            this.start = start;
        }
    }

    public static Object open(Object resource, MethodHandle original) throws Throwable {
        Preparation cache = Preparation.active;
        if (cache == null || unavailable) return original.invoke(resource);
        long start = Preparation.begin();
        Preparation.Key key;
        try {
            if (supplier == null) bind(resource.getClass());
            key = cache.packs.model(supplier.get(resource));
        } catch (Exception | LinkageError incompatible) {
            unavailable = true;
            return original.invoke(resource);
        }
        if (key == null) return original.invoke(resource);
        byte[] recipe = cache.get(key);
        if (recipe != null) {
            try {
                Object model = bindings.decode(recipe);
                cache.sample(key.kind, start, true);
                return model;
            } catch (Exception | LinkageError invalid) {
                // Use the original parser and replace the unusable recipe.
            }
        }
        return new Input((Reader) original.invoke(resource), key, start);
    }

    public static Object read(Reader reader, MethodHandle original) throws Throwable {
        if (!(reader instanceof Input)) return original.invoke(reader);
        Input input = (Input) reader;
        Object result = original.invoke(reader);
        Preparation cache = Preparation.active;
        try {
            if (cache != null && result != null) {
                bindings.record(cache, input.key, result);
                cache.sample(input.key.kind, input.start, false);
            }
        } catch (IOException unsupported) {
            // An unrecognized shape is local to this model.
        } catch (Exception | LinkageError incompatible) {
            unavailable = true;
        }
        return result;
    }

    void record(Preparation cache, Preparation.Key key, Object result) throws Exception {
        Object dependency = parent.invoke(result);
        boolean explicit = geometry.invoke(result) != null || light.invoke(result) != null
            || ambient.invoke(result) != null || transforms.invoke(result) != null;
        Map<?, ?> graph = (Map<?, ?>) values.invoke(slots.invoke(result));
        if (graph.size() > 32) return;
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        DataOutputStream out = new DataOutputStream(bytes);
        out.writeUTF(dependency == null ? "" : dependency.toString());
        out.writeBoolean(explicit);
        if (explicit) cuboids.write(out, result);
        out.writeByte(graph.size());
        for (Map.Entry<?, ?> entry : graph.entrySet()) {
            out.writeUTF((String) entry.getKey());
            Object data = entry.getValue();
            boolean link = target.getDeclaringClass().isInstance(data);
            out.writeBoolean(link);
            if (link) {
                out.writeUTF((String) target.invoke(data));
            } else {
                Object paint = value.invoke(data);
                out.writeUTF(sprite.invoke(paint).toString());
                out.writeBoolean((Boolean) translucent.invoke(paint));
            }
        }
        if (bytes.size() <= 65536) cache.replace(key, bytes.toByteArray());
    }

    private static boolean flag(DataInputStream in) throws IOException {
        int tag = in.readUnsignedByte();
        if (tag > 1) throw new IOException();
        return tag == 1;
    }

    Object decode(byte[] recipe) throws Exception {
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(recipe));
        if (recipe.length > 65536) throw new IOException();
        Object[] fields = new Object[6];
        String dependency = in.readUTF();
        fields[5] = dependency.isEmpty() ? null : parse.invoke(null, dependency);
        if (flag(in)) cuboids.read(in, fields);
        Object graph = builder.newInstance();
        int count = in.readUnsignedByte();
        if (count > 32) throw new IOException();
        for (int i = 0; i < count; i++) {
            String name = in.readUTF();
            if (flag(in)) {
                reference.invoke(graph, name, in.readUTF());
            } else {
                Object id = parse.invoke(null, in.readUTF());
                texture.invoke(graph, name, material.newInstance(id, flag(in)));
            }
        }
        if (in.available() != 0) throw new IOException();
        fields[4] = build.invoke(graph);
        return model.newInstance(fields);
    }
}
