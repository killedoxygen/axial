package axial.runtime;

import com.google.gson.*;
import java.io.*;
import java.lang.invoke.MethodHandle;

/** Rebuild the parsed, ordered model tree. Minecraft still resolves references,
 * constructs the model and bakes against the current atlas and pack stack. */
public final class ModelRecipe {
    private static final int LIMIT = 16384;

    public static Object read(Gson gson, Reader source, Class<?> type, MethodHandle original) throws Throwable {
        Preparation cache = Preparation.active;
        Preparation.Key key = cache == null ? null : cache.packs.take(source);
        if (key == null) return original.invoke(gson, source, type);
        byte[] bytes = cache.get(key);
        if (bytes != null) {
            JsonObject tree = decode(bytes);
            if (tree != null) {
                cache.sample(key.kind, true);
                return gson.fromJson(tree, type);
            }
        }
        // Only the exact supplier from the verified built-in archive reaches here.
        JsonElement tree = (JsonElement) original.invoke(gson, source, JsonElement.class);
        Object result = gson.fromJson(tree, type);
        cache.sample(key.kind, false);
        try {
            ByteArrayOutputStream data = new ByteArrayOutputStream();
            write(new DataOutputStream(data), tree, 0);
            if (data.size() <= LIMIT) cache.replace(key, data.toByteArray());
        } catch (IOException unsupported) {
            // Keep the live result even for a model outside the recipe grammar.
        }
        return result;
    }

    private static void write(DataOutputStream out, JsonElement value, int depth) throws IOException {
        if (depth > 16 || out.size() > LIMIT) throw new IOException();
        if (value.isJsonObject()) {
            java.util.Set<java.util.Map.Entry<String, JsonElement>> fields = value.getAsJsonObject().entrySet();
            out.writeByte('o');
            out.writeShort(fields.size());
            for (java.util.Map.Entry<String, JsonElement> entry : fields) {
                out.writeUTF(entry.getKey());
                write(out, entry.getValue(), depth + 1);
            }
        } else if (value.isJsonArray()) {
            out.writeByte('a');
            out.writeShort(value.getAsJsonArray().size());
            for (JsonElement item : value.getAsJsonArray()) write(out, item, depth + 1);
        } else if (value.isJsonPrimitive()) {
            JsonPrimitive primitive = value.getAsJsonPrimitive();
            if (primitive.isBoolean()) out.writeByte(primitive.getAsBoolean() ? 't' : 'f');
            else {
                out.writeByte(primitive.isNumber() ? 'n' : 's');
                out.writeUTF(primitive.getAsString());
            }
        } else throw new IOException();
    }

    static JsonObject decode(byte[] bytes) {
        if (bytes.length > LIMIT) return null;
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(bytes));
        try {
            JsonElement value = read(in, 0);
            if (in.available() == 0 && value.isJsonObject()) return value.getAsJsonObject();
        } catch (IOException | RuntimeException invalid) {
            // A corrupt recipe must not consume the live reader.
        }
        return null;
    }

    private static JsonElement read(DataInputStream in, int depth) throws IOException {
        if (depth > 16) throw new IOException();
        switch (in.readUnsignedByte()) {
            case 'o': {
                JsonObject object = new JsonObject();
                for (int n = in.readUnsignedShort(); n > 0; n--) object.add(in.readUTF(), read(in, depth + 1));
                return object;
            }
            case 'a': {
                JsonArray array = new JsonArray();
                for (int n = in.readUnsignedShort(); n > 0; n--) array.add(read(in, depth + 1));
                return array;
            }
            case 't': return new JsonPrimitive(true);
            case 'f': return new JsonPrimitive(false);
            case 's': return new JsonPrimitive(in.readUTF());
            case 'n': {
                String literal = in.readUTF();
                if (literal.length() > 64 || literal.isEmpty()) throw new IOException();
                try {
                    int number = Integer.parseInt(literal);
                    if (Integer.toString(number).equals(literal)) return new JsonPrimitive(number);
                } catch (NumberFormatException decimal) {
                    // Preserve the exact decimal spelling for Gson.
                }
                JsonElement number = new JsonParser().parse(literal);
                if (!number.isJsonPrimitive() || !number.getAsJsonPrimitive().isNumber()) throw new IOException();
                return number;
            }
            default: throw new IOException();
        }
    }
}
