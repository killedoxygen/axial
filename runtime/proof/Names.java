package axial;

import java.util.*;
import java.util.regex.Pattern;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.commons.Remapper;

/** Translates the names of the game's source into those of its client, by the mappings that its publisher gives. */
final class Names extends Remapper {
    private static final Pattern LOCATION = Pattern.compile("^\\d+:\\d+:");
    private final Map<String, String> classes = new HashMap<>();
    private final Map<Symbol, String> members = new HashMap<>();

    Names(String mappings) {
        super(Opcodes.ASM9);
        String owner = null;
        for (String line : (Iterable<String>) mappings.lines()::iterator) {
            if (line.isBlank() || line.stripLeading().startsWith("#")) continue;
            int arrow = line.lastIndexOf(" -> ");
            String target = line.substring(arrow + 4);
            if (line.endsWith(":")) {
                owner = line.substring(0, arrow).replace('.', '/');
                unique(classes, owner, target.substring(0, target.length() - 1).replace('.', '/'));
                continue;
            }
            String left = LOCATION.matcher(line.substring(0, arrow).strip()).replaceFirst("");
            int space = left.indexOf(' ');
            String result = descriptorOf(left.substring(0, space)), signature = left.substring(space + 1);
            int open = signature.indexOf('(');
            var desc = new StringBuilder();
            if (open >= 0) {
                String args = signature.substring(open + 1, signature.indexOf(')'));
                desc.append('(');
                if (!args.isEmpty()) for (String param : args.split(",")) desc.append(descriptorOf(param));
                desc.append(')');
            }
            unique(members, new Symbol(owner, open < 0 ? signature : signature.substring(0, open), desc.append(result).toString()), target);
        }
    }

    @Override public String map(String name) { return classes.getOrDefault(name, name); }

    Symbol symbol(String owner, String name, String descriptor) {
        return new Symbol(map(owner), members.getOrDefault(new Symbol(owner, name, descriptor), name),
            descriptor.startsWith("(") ? mapMethodDesc(descriptor) : mapDesc(descriptor));
    }

    private static <K> void unique(Map<K, String> map, K key, String value) {
        String old = map.putIfAbsent(key, value);
        if (old != null && !old.equals(value)) throw new IllegalArgumentException("AMBIGUOUS_MAPPING");
    }

    private static String descriptorOf(String java) {
        if (java.endsWith("[]")) return "[" + descriptorOf(java.substring(0, java.length() - 2));
        return switch (java) {
            case "void" -> "V"; case "boolean" -> "Z"; case "byte" -> "B";
            case "char" -> "C"; case "short" -> "S"; case "int" -> "I";
            case "long" -> "J"; case "float" -> "F"; case "double" -> "D";
            default -> "L" + java.replace('.', '/') + ";";
        };
    }
}
