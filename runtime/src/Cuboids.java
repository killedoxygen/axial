package axial;

import java.io.*;
import java.lang.reflect.*;
import java.util.*;

/** Closed set of record layouts for the named clients. Only the bindings select
 * constructors. Rotation matrices are derived by Minecraft, never deserialized. */
final class Cuboids {
    private static final String PACKAGE = "net.minecraft.client.resources.model.cuboid.";
    private final Map<Class<?>, Layout> records = new HashMap<>();
    private final Class<?> direction = Class.forName("net.minecraft.core.Direction");
    private final Class<?> rotation = type("CuboidRotation$RotationValue");
    private final Class<?> single = type("CuboidRotation$SingleAxisRotation");
    private final Class<?> euler = type("CuboidRotation$EulerXYZRotation");
    private final Class<?> cuboidRotation = type("CuboidRotation");
    private final Class<?> uv = type("CuboidFace$UVs");
    private final Class<?> face = type("CuboidFace");
    private final Class<?> element = type("CuboidModelElement");
    private final Class<?> transform = type("ItemTransform");
    private final Class<?> transforms = type("ItemTransforms");
    private final Object identity = transform.getField("NO_TRANSFORM").get(null);
    private final Object defaults = transforms.getField("NO_TRANSFORMS").get(null);
    private final Layout model;

    private static Class<?> type(String name) throws ClassNotFoundException {
        return Class.forName(PACKAGE + name);
    }

    Cuboids(Class<?> modelType) throws ReflectiveOperationException {
        model = new Layout(modelType, null, "geometry guiLight ambientOcclusion transforms");
        records.put(model.types[0], new Layout(type("UnbakedCuboidGeometry"), type("UnbakedCuboidGeometry"), "elements"));
        records.put(Class.forName("org.joml.Vector3fc"),
            new Layout(Class.forName("org.joml.Vector3fc"), Class.forName("org.joml.Vector3f"), "x y z"));
        bind(transform, "rotation translation scale");
        bind(transforms, "thirdPersonLeftHand thirdPersonRightHand firstPersonLeftHand firstPersonRightHand "
            + "head gui ground fixed fixedFromBottom");
        bind(single, "axis angle");
        bind(euler, "x y z");
        bind(cuboidRotation, "origin value rescale");
        bind(uv, "minU minV maxU maxV");
        bind(face, "cullForDirection tintIndex texture uvs rotation");
        String shade;
        try {
            element.getMethod("shade");
            shade = "shade";
        } catch (NoSuchMethodException newer) {
            shade = "shadeDirectionOverride";
        }
        bind(element, "from to faces rotation " + shade + " lightEmission");
    }

    private void bind(Class<?> type, String names) throws ReflectiveOperationException {
        records.put(type, new Layout(type, type, names));
    }

    private static final class Layout {
        final Method[] getters;
        final Class<?>[] types;
        final Constructor<?> constructor;

        Layout(Class<?> owner, Class<?> implementation, String names) throws ReflectiveOperationException {
            String[] fields = names.split(" ");
            getters = new Method[fields.length];
            types = new Class<?>[fields.length];
            for (int i = 0; i < fields.length; i++) {
                getters[i] = owner.getMethod(fields[i]);
                types[i] = getters[i].getReturnType();
            }
            constructor = implementation == null ? null : implementation.getConstructor(types);
        }
    }

    void write(DataOutputStream out, Object source) throws Exception {
        for (Method field : model.getters) write(out, field.getReturnType(), field.invoke(source));
    }

    void read(DataInputStream in, Object[] fields) throws Exception {
        for (int i = 0; i < model.types.length; i++) fields[i] = read(in, model.types[i], true);
    }

    private void write(DataOutputStream out, Class<?> type, Object value) throws Exception {
        if (type == float.class) out.writeFloat((Float) value);
        else if (type == int.class) out.writeInt((Integer) value);
        else if (type == boolean.class) out.writeBoolean((Boolean) value);
        else if (type == String.class) out.writeUTF((String) value);
        else if (type == List.class) {
            List<?> elements = (List<?>) value;
            if (elements.size() > 64) throw new IOException();
            out.writeByte(elements.size());
            for (Object part : elements) write(out, element, part);
        } else if (type == Map.class) {
            Map<?, ?> faces = (Map<?, ?>) value;
            if (!(faces instanceof EnumMap) || faces.size() > 6) throw new IOException();
            out.writeByte(faces.size());
            for (Map.Entry<?, ?> side : faces.entrySet()) {
                write(out, direction, side.getKey());
                write(out, face, side.getValue());
            }
        } else if (value == null) out.writeByte(0);
        else if (type == Boolean.class) out.writeByte((Boolean) value ? 1 : 2);
        else if (type.isEnum()) out.writeByte(1 + ((Enum<?>) value).ordinal());
        else if (value == identity || value == defaults) out.writeByte(2);
        else {
            if (type == rotation) type = value.getClass();
            Layout layout = records.get(type);
            if (layout == null || value.getClass() != layout.constructor.getDeclaringClass()) throw new IOException();
            out.writeByte(type == euler ? 2 : 1);
            for (Method field : layout.getters) write(out, field.getReturnType(), field.invoke(value));
        }
    }

    @SuppressWarnings({"rawtypes", "unchecked"})
    private Object read(DataInputStream in, Class<?> type, boolean optional) throws Exception {
        if (type == float.class) {
            float n = in.readFloat();
            if (!Float.isFinite(n)) throw new IOException();
            return n;
        }
        if (type == int.class) return in.readInt();
        if (type == String.class) return in.readUTF();
        int tag = in.readUnsignedByte();
        if (type == List.class) {
            if (tag > 64) throw new IOException();
            List<Object> parts = new ArrayList<>(tag);
            for (int i = 0; i < tag; i++) parts.add(read(in, element, false));
            return parts;
        }
        if (type == Map.class) {
            if (tag > 6) throw new IOException();
            Map faces = new EnumMap(direction);
            for (int i = 0; i < tag; i++)
                if (faces.put(read(in, direction, false), read(in, face, false)) != null) throw new IOException();
            return faces;
        }
        if (type == boolean.class && tag < 2) return tag == 1;
        if (tag == 0) {
            if (optional) return null;
            throw new IOException();
        }
        if (type.isEnum()) {
            Object[] values = type.getEnumConstants();
            if (tag > values.length) throw new IOException();
            return values[tag - 1];
        }
        if (type == Boolean.class && tag <= 2) return tag == 1;
        if (tag == 2 && type == transform) return identity;
        if (tag == 2 && type == transforms) return defaults;
        if (type == rotation && tag <= 2) type = tag == 1 ? single : euler;
        else if (tag != 1) throw new IOException();
        Layout layout = records.get(type);
        if (layout == null) throw new IOException();
        Object[] fields = new Object[layout.types.length];
        for (int i = 0; i < fields.length; i++) {
            Class<?> field = layout.types[i];
            fields[i] = read(in, field, field == direction || field == cuboidRotation || field == uv);
        }
        return layout.constructor.newInstance(fields);
    }
}
