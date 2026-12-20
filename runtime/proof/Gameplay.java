package proof;

import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.util.function.*;
import java.util.stream.LongStream;

import static proof.Registry.*;

/** Differential observer. Serialize actual game results, including order and raw floating point bits. */
final class Gameplay {
    private final Registry registry;
    private final MessageDigest hash = MessageDigest.getInstance("SHA-256");
    private final DataOutputStream out = new DataOutputStream(new DigestOutputStream(OutputStream.nullOutputStream(), hash));
    private final List<Object> states = new ArrayList<>(), shapes = new ArrayList<>();
    private final IdentityHashMap<Object,Integer> ids = new IdentityHashMap<>();
    private final boolean separate = Runtime.version().feature() >= 25;
    private final Class<?> shape = type("VoxelShape"), box = type("AABB"), axis = type("Direction$Axis");
    private final Class<?> getter = type("BlockGetter"), pos = type("BlockPos"), container = type("PalettedContainer");
    private final Method outline = method("BlockBehaviour$BlockStateBase.getShape", getter, pos);
    private final Method collision = method("BlockBehaviour$BlockStateBase.getCollisionShape", getter, pos);
    private final Method support = method("BlockBehaviour$BlockStateBase.getBlockSupportShape", getter, pos);
    private final Method occlusion = separate ? method("BlockBehaviour$BlockStateBase.getOcclusionShape")
        : method("BlockBehaviour$BlockStateBase.getOcclusionShape", getter, pos);
    private final Method get = method("PalettedContainerRO.get", int.class, int.class, int.class);
    private final Method copy = method("PalettedContainer.copy"), recreate = method("PalettedContainerRO.recreate");
    private final Class<?> layout = type(separate ? "Strategy" : "PalettedContainer$Strategy");
    private final Object map = field("Block.BLOCK_STATE_REGISTRY").get(null);
    private final Object strategy = separate ? method("Strategy.createForBlockStates", type("IdMap")).invoke(null, map)
        : field("PalettedContainer$Strategy.SECTION_STATES").get(null);
    private final Object ops = field("NbtOps.INSTANCE").get(null);
    private final Class<?> codecType = type("com.mojang.serialization.Codec"), opsType = type("com.mojang.serialization.DynamicOps");
    private Object codec;
    private int sections, hits, partialHits;
    private final List<Object> partial = new ArrayList<>();

    Gameplay(Registry registry) throws Exception { this.registry = registry; }

    void fixture(String name, List<?> values) {
        switch (name) {
            case "minecraft:oak_slab", "minecraft:oak_stairs", "minecraft:cobblestone_wall",
                 "minecraft:oak_fence", "minecraft:cauldron", "minecraft:piston", "minecraft:scaffolding" ->
                partial.addAll(values);
        }
    }

    void state(Object state, Object view, Object zero) throws Exception {
        ids.put(state, states.size());
        states.add(state);
        Object value = collision.invoke(state, view, zero);
        shapes.add(value);
        registry.bounds(out, value);
        registry.bounds(out, outline.invoke(state, view, zero));
        registry.bounds(out, support.invoke(state, view, zero));
        registry.bounds(out, separate ? occlusion.invoke(state) : occlusion.invoke(state, view, zero));
    }

    private static Object result(Object result) throws Exception {
        Method value = type("com.mojang.serialization.DataResult").getMethod("result");
        return ((Optional<?>) value.invoke(result)).orElseThrow();
    }

    private void values(Object section) throws Exception {
        for (int i = 0; i < 4096; i++)
            out.writeInt(ids.get(get.invoke(section, i & 15, i >>> 8, i >>> 4 & 15)));
    }

    private Object pack(Object section) throws Exception {
        return separate ? method("PalettedContainerRO.pack", layout).invoke(section, strategy)
            : method("PalettedContainerRO.pack", type("IdMap"), layout).invoke(section, map, strategy);
    }

    private byte[] network(Object value, Object target) throws Exception {
        Class<?> buffer = type("io.netty.buffer.ByteBuf"), friendly = type("FriendlyByteBuf");
        Object bytes = type("io.netty.buffer.Unpooled").getMethod("buffer").invoke(null);
        try {
            Object wire = friendly.getConstructor(buffer).newInstance(bytes);
            method("PalettedContainerRO.write", friendly).invoke(value, wire);
            var contents = new byte[(int) buffer.getMethod("readableBytes").invoke(bytes)];
            buffer.getMethod("getBytes", int.class, byte[].class).invoke(bytes, 0, contents);
            if (target != null) {
                method("PalettedContainer.read", friendly).invoke(target, wire);
                if ((int) buffer.getMethod("readableBytes").invoke(bytes) != 0) throw new AssertionError("trailing data");
            }
            return contents;
        } finally {
            buffer.getMethod("release").invoke(bytes);
        }
    }

    private void roundTrip(Object value) throws Exception {
        values(value);
        values(copy.invoke(value));
        Object wire = recreate.invoke(value);
        byte[] expected = network(value, wire);
        if (!Arrays.equals(expected, network(wire, null))) throw new AssertionError("network round trip");
        out.writeInt(expected.length);
        out.write(expected);
        values(wire);

        Object packed = pack(value);
        var entries = (List<?>) method("PalettedContainerRO$PackedData.paletteEntries").invoke(packed);
        out.writeInt(entries.size());
        for (Object entry : entries) out.writeInt(ids.get(entry));
        var storage = (Optional<?>) method("PalettedContainerRO$PackedData.storage").invoke(packed);
        long[] words = storage.isPresent() ? ((LongStream) storage.get()).toArray() : new long[0];
        out.writeInt(words.length);
        for (long word : words) out.writeLong(word);
        var desc = type("PalettedContainerRO$PackedData");
        var unpack = container.getDeclaredMethod(Registry.symbol("PalettedContainer.unpack"),
            separate ? new Class<?>[]{layout, desc} : new Class<?>[]{type("IdMap"), layout, desc});
        unpack.setAccessible(true);
        values(result(separate ? unpack.invoke(null, strategy, pack(value)) : unpack.invoke(null, map, strategy, pack(value))));

        Object tag = result(codecType.getMethod("encodeStart", opsType, Object.class).invoke(codec, ops, value));
        method("NbtIo.write", type("CompoundTag"), DataOutput.class).invoke(null, tag, out);
        values(decode(tag));
        var count = type("PalettedContainer$CountConsumer");
        Object receiver = Proxy.newProxyInstance(count.getClassLoader(), new Class<?>[]{count}, (proxy, call, args) -> {
            out.writeInt(ids.get(args[0]));
            out.writeInt((int) args[1]);
            return null;
        });
        method("PalettedContainerRO.count", count).invoke(value, receiver);
        var all = new ArrayList<>();
        method("PalettedContainerRO.getAll", Consumer.class).invoke(value, (Consumer<Object>) all::add);
        out.writeInt(all.size());
        for (Object item : all) out.writeInt(ids.get(item));
        for (Object item : List.of(states.get(0), states.get(16), states.get(400)))
            out.writeBoolean((boolean) method("PalettedContainerRO.maybeHas", Predicate.class)
                .invoke(value, (Predicate<Object>) v -> v == item));
    }

    private Object decode(Object tag) throws Exception {
        return result(codecType.getMethod("parse", opsType, Object.class).invoke(codec, ops, tag));
    }

    private void foreign(Object value) throws Exception {
        Field binding = field("PalettedContainer.data");
        Object data = binding.get(value);
        Class<?> storage = type("BitStorage");
        Object words = field("PalettedContainer$Data.storage").get(data);
        int[] calls = {0};
        Method unpack = method("BitStorage.unpack", int[].class);
        Object wrapper = Proxy.newProxyInstance(storage.getClassLoader(), new Class<?>[]{storage}, (proxy, call, args) -> {
            if (call.equals(unpack)) calls[0]++;
            return call.invoke(words, args);
        });
        var ctor = data.getClass().getDeclaredConstructors()[0];
        ctor.setAccessible(true);
        binding.set(value, ctor.newInstance(field("PalettedContainer$Data.configuration").get(data), wrapper,
            field("PalettedContainer$Data.palette").get(data)));
        values(value);
        pack(value);
        if (calls[0] != 1) throw new AssertionError("foreign storage bypassed");
    }

    private void palettes() throws Exception {
        Object air = states.get(0), stateCodec = field("BlockState.CODEC").get(null);
        Class<?> id = type("IdMap");
        codec = separate ? method("PalettedContainer.codecRW", codecType, layout, Object.class).invoke(null, stateCodec, strategy, air)
            : method("PalettedContainer.codecRW", id, codecType, layout, Object.class).invoke(null, map, stateCodec, strategy, air);
        Object value = separate ? container.getConstructor(Object.class, layout).newInstance(air, strategy)
            : container.getConstructor(id, Object.class, layout).newInstance(map, air, strategy);
        Class<?>[] signature = {int.class, int.class, int.class, Object.class};
        var set = method("PalettedContainer.set", signature);
        var swap = method("PalettedContainer.getAndSet", signature);
        var unchecked = method("PalettedContainer.getAndSetUnchecked", signature);
        var acquire = method("PalettedContainer.acquire");
        var release = method("PalettedContainer.release");
        sweep(value);
        if (hits != 0) throw new AssertionError("contacts in empty section");
        int previous = 1;
        for (int size : new int[]{1, 2, 16, 17, 32, 33, 64, 65, 128, 129, 256, 257, 601}) {
            for (int i = previous; i < size; i++) {
                int index = i * 2339 & 4095;
                Object[] args = {index & 15, index >>> 8, index >>> 4 & 15, states.get(i)};
                if (i % 3 == 0) set.invoke(value, args);
                else if (i % 3 == 1) out.writeInt(ids.get(swap.invoke(value, args)));
                else {
                    acquire.invoke(value);
                    try { out.writeInt(ids.get(unchecked.invoke(value, args))); }
                    finally { release.invoke(value); }
                }
            }
            roundTrip(value);
            if (size == 1 || size == 65) foreign(copy.invoke(value));
            previous = size;
        }
        try {
            set.invoke(value, 0, 1000, 0, air);
            throw new AssertionError("invalid index accepted");
        } catch (InvocationTargetException failure) {
            out.writeUTF(failure.getCause().getClass().getName());
        }
        set.invoke(value, 0, 0, 0, air);
        // Natural sections can be entirely solid. Force partial, translated shapes through the iterator.
        Object mixed = recreate.invoke(value);
        for (int i = 0; i < 4096; i++)
            set.invoke(mixed, i & 15, i >>> 8, i >>> 4 & 15, partial.get(i * 83 % partial.size()));
        sweep(mixed);
        partialHits = hits;
        if (partialHits == 0) throw new AssertionError("no partial shape contacts");
        hits = 0;
        if (Files.exists(Path.of("sections.nbt"))) {
            try (var input = new DataInputStream(Files.newInputStream(Path.of("sections.nbt")))) {
                while (input.available() > 0) {
                    var section = decode(method("NbtIo.read", DataInput.class).invoke(null, input));
                    roundTrip(section);
                    sweep(section);
                    sections++;
                }
            }
            if (sections == 0 || hits == 0) throw new AssertionError("empty chunk sample");
        }
    }

    private void sweep(Object value) throws Exception {
        Object section = type("LevelChunkSection").getConstructor(container, type("PalettedContainerRO")).newInstance(value, null);
        Class<?> view = type("CollisionGetter");
        Method read = method("LevelChunkSection.getBlockState", int.class, int.class, int.class);
        Method fluid = method("LevelChunkSection.getFluidState", int.class, int.class, int.class);
        Method clear = method("CollisionGetter.noCollision", type("Entity"), box);
        Method entities = method("CollisionGetter.getEntityCollisions", type("Entity"), box);
        var occupants = new ArrayList<Object>();
        Object solid = method("Shapes.block").invoke(null);
        Method getChunk = method("CollisionGetter.getChunkForCollisions", int.class, int.class);
        Method getState = method("BlockGetter.getBlockState", pos), getFluid = method("BlockGetter.getFluidState", pos);
        var x = method("Vec3i.getX");
        var y = method("Vec3i.getY");
        var z = method("Vec3i.getZ");
        Object level = Proxy.newProxyInstance(view.getClassLoader(), new Class<?>[]{view}, (proxy, call, args) -> {
            if (call.isDefault()) return InvocationHandler.invokeDefault(proxy, call, args);
            if (call.equals(entities)) return occupants;
            if (call.equals(getChunk)) return proxy;
            if (call.equals(getState) || call.equals(getFluid))
                return (call.equals(getState) ? read : fluid).invoke(section, (int) x.invoke(args[0]) & 15, (int) y.invoke(args[0]) & 15, (int) z.invoke(args[0]) & 15);
            throw new AssertionError(call);
        });
        var collisions = type("BlockCollisions").getConstructor(view, type("Entity"), box, boolean.class, BiFunction.class);
        var cube = box.getConstructor(double.class, double.class, double.class, double.class, double.class, double.class);
        BiFunction<Object,Object,Object> collect = (where, shape) -> {
            try {
                for (Method coordinate : List.of(x, y, z)) out.writeInt((int) coordinate.invoke(where));
                return shape;
            } catch (Exception failure) { throw new AssertionError(failure); }
        };
        for (int i = 0; i < 80; i++) {
            double u = (i * 13 & 15) - 0.3, v = i * 7 & 15, w = i * 5 & 15;
            Object bounds = cube.newInstance(u, v, w, u + 0.6, v + 1.8, w + 0.6);
            boolean free = (boolean) clear.invoke(level, null, bounds);
            out.writeBoolean(free);
            occupants.add(solid);
            if ((boolean) clear.invoke(level, null, bounds)) throw new AssertionError("ignored entity collision");
            occupants.clear();
            var iterator = (Iterator<?>) collisions.newInstance(level, null, bounds, i % 3 == 0, collect);
            if (i % 3 != 0 && iterator.hasNext() == free)
                throw new AssertionError("inconsistent block contact");
            while (iterator.hasNext()) {
                registry.bounds(out, iterator.next());
                hits++;
            }
            out.writeInt(-1);
        }
    }

    private void queries() throws Exception {
        var make = method("Shapes.box", double.class, double.class, double.class, double.class, double.class, double.class);
        var cube = box.getConstructor(double.class, double.class, double.class, double.class, double.class, double.class);
        var op = type("BooleanOp");
        var face = type("Direction");
        var join = method("Shapes.joinIsNotEmpty", shape, shape, op);
        var union = method("Shapes.joinUnoptimized", shape, shape, op);
        var cover = method("Shapes.faceShapeOccludes", shape, shape);
        var block = method(separate ? "Shapes.blockOccludes" : "Shapes.blockOccudes", shape, shape, face);
        var merged = method("Shapes.mergedFaceOccludes", shape, shape, face);
        var move = method("VoxelShape.collide", axis, box, double.class);
        var sweep = method("Shapes.collide", axis, box, Iterable.class, double.class);
        Object[] axes = axis.getEnumConstants(), sides = face.getEnumConstants();
        var operations = new ArrayList<>();
        for (String name : List.of("AND", "OR", "ONLY_FIRST", "ONLY_SECOND", "NOT_SAME"))
            operations.add(field("BooleanOp." + name).get(null));
        int registered = shapes.size();
        for (int i = 0; i < 64; i++)
            shapes.add(make.invoke(null, 0d, 0d, 0d, (i % 4 + 1) / 4d, (i / 4 % 4 + 1) / 4d, (i / 16 + 1) / 4d));
        var rng = new Random(8127);
        double[] edges = {-0d, 0d, 1, -1, 1e-7, -1e-7, Math.nextDown(1e-7), Math.nextUp(1e-7),
            Double.NaN, Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY};
        for (int i = 0; i < 2048; i++) {
            double x = i % 2 == 0 ? 1 + edges[i % 8] : rng.nextDouble() * 2;
            var a = make.invoke(null, 0.01, 0.11, 0.21, 1d, 1.1, 1.4);
            var b = make.invoke(null, x, 0.13, 0.17, x + 0.8, 1.5, 1.3);
            out.writeBoolean((boolean) join.invoke(null, a, b, operations.get(0)));
        }
        for (int i = 0; i < registered + 4096; i++) {
            Object a = shapes.get(i < registered ? i : registered + (i - registered) / 64);
            Object b = shapes.get(i < registered ? rng.nextInt(registered) : registered + (i - registered) % 64);
            for (Object operation : operations) {
                out.writeBoolean((boolean) join.invoke(null, a, b, operation));
                if (i >= registered || i % 37 == 0) registry.bounds(out, union.invoke(null, a, b, operation));
            }
            out.writeBoolean((boolean) cover.invoke(null, a, b));
            for (Object side : sides) {
                out.writeBoolean((boolean) block.invoke(null, a, b, side));
                out.writeBoolean((boolean) merged.invoke(null, a, b, side));
            }
            double distance = i % 2 == 0 ? edges[i % edges.length] : rng.nextDouble() * 4 - 2;
            double low = i % 4 == 0 ? edges[i / 4 % 8] : rng.nextDouble() * 2 - 1;
            double high = i % 7 == 0 ? low : low + 0.6;
            Object bounds = cube.newInstance(low, low, low, high, high, high);
            for (Object direction : axes) {
                out.writeLong(Double.doubleToRawLongBits((double) move.invoke(a, direction, bounds, distance)));
                out.writeLong(Double.doubleToRawLongBits((double) sweep.invoke(null, direction, bounds, List.of(a, b), distance)));
            }
        }
    }

    void verify() throws Exception {
        palettes();
        String palette = HexFormat.of().formatHex(hash.digest());
        queries();
        Files.writeString(Path.of("gameplay.txt"), "states=" + states.size() + " sections=" + sections + " hits=" + hits
            + " partialHits=" + partialHits + " palette=" + palette + " queries=" + HexFormat.of().formatHex(hash.digest()) + "\n", StandardOpenOption.CREATE_NEW);
    }
}
