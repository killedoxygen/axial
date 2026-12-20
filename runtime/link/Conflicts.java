package axial.link;

import java.util.*;
import java.util.function.UnaryOperator;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.tree.*;
import org.spongepowered.asm.mixin.extensibility.IMixinInfo;
import org.spongepowered.asm.mixin.extensibility.IMixinConfig;
import org.spongepowered.asm.mixin.refmap.IReferenceMapper;
import static org.objectweb.asm.Opcodes.*;

/** Only a fully resolved, disjoint edit can share a helper. Owners still require a live bytecode match. */
final class Conflicts {
    static final int HEADERS = ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES;
    private static final String MIXIN = "Lorg/spongepowered/asm/mixin/";
    private static final List<String> INJECTIONS = Arrays.asList("Inject", "Redirect", "ModifyArg", "ModifyArgs",
        "ModifyConstant", "ModifyVariable");

    static boolean widened(ClassNode source, ClassNode modified, Set<String> members) {
        if (members.isEmpty() || source.access != modified.access || !source.interfaces.equals(modified.interfaces))
            return true;
        for (FieldNode field : source.fields) if (members.contains(field.name + field.desc)
                && modified.fields.stream().noneMatch(f -> f.name.equals(field.name)
                    && f.desc.equals(field.desc) && f.access == field.access)) return true;
        for (MethodNode method : source.methods) if (members.contains(method.name + method.desc)
                && modified.methods.stream().noneMatch(m -> m.name.equals(method.name)
                    && m.desc.equals(method.desc) && m.access == method.access)) return true;
        return false;
    }

    static boolean any(Set<IMixinInfo> mixins, ClassNode source, Set<String> members) throws Exception {
        if (members.isEmpty() || mixins.size() > 128) return true;
        for (IMixinInfo mixin : mixins) {
            IMixinConfig config = mixin.getConfig();
            if (config.getPlugin() != null || mixin.getTargetClasses().size() != 1) return true;
            java.lang.reflect.Method get = config.getClass().getMethod("getReferenceMapper");
            get.setAccessible(true);
            IReferenceMapper mapper = (IReferenceMapper) get.invoke(config);
            if (touches(header(mixin), source, members, key -> mapper.remap(mixin.getClassRef(), key)))
                return true;
        }
        return false;
    }

    static ClassNode header(IMixinInfo mixin) {
        try {
            return mixin.getClassNode(HEADERS);
        } catch (RuntimeException | LinkageError unsupported) {
            // Some providers only accept the default reader mode.
            return mixin.getClassNode(0);
        }
    }

    private static List<AnnotationNode> annotations(List<AnnotationNode> visible, List<AnnotationNode> invisible) {
        List<AnnotationNode> result = new ArrayList<>();
        if (visible != null) result.addAll(visible);
        if (invisible != null) result.addAll(invisible);
        return result;
    }

    static boolean touches(ClassNode mixin, ClassNode source, Set<String> members, UnaryOperator<String> remap) {
        for (FieldNode f : mixin.fields) {
            List<AnnotationNode> annotations = annotations(f.visibleAnnotations, f.invisibleAnnotations);
            boolean shadow = false, mutable = false;
            for (AnnotationNode a : annotations) {
                if (a.desc.equals(MIXIN + "Mutable;")) mutable = true;
                if (a.desc.equals(MIXIN + "Shadow;")) {
                    if (a.values != null) return true;
                    shadow = true;
                }
            }
            if (shadow && source.fields.stream().noneMatch(field -> field.name.equals(f.name)
                    && field.desc.equals(f.desc))) return true;
            if (members.contains(f.name + f.desc) && (!shadow || mutable || (f.access & ACC_FINAL) == 0)) return true;
        }
        for (MethodNode method : mixin.methods) {
            if (method.name.startsWith("<")) {
                if (members.stream().anyMatch(k -> k.startsWith(method.name))) return true;
                continue;
            }
            if (members.contains(method.name + method.desc)) return true;
            boolean resolved = false;
            for (AnnotationNode a : annotations(method.visibleAnnotations, method.invisibleAnnotations)) {
                if (a.desc.equals(MIXIN + "gen/Accessor;") || a.desc.equals(MIXIN + "gen/Invoker;")) {
                    if (a.values == null || a.values.size() != 2 || !a.values.get(0).equals("value")) return true;
                    String key = remap.apply((String) a.values.get(1));
                    if (a.desc.endsWith("Invoker;") ? conflict(source, members, key) : field(source, members, key))
                        return true;
                } else if (a.desc.equals(MIXIN + "Overwrite;")) {
                    if (a.values != null || conflict(source, members, method.name + method.desc)) return true;
                } else if (a.desc.startsWith(MIXIN + "injection/")) {
                    String kind = a.desc.substring(a.desc.lastIndexOf('/') + 1, a.desc.length() - 1);
                    if (!INJECTIONS.contains(kind) || a.values == null) return true;
                    List<?> targets = null;
                    for (int i = 0; i < a.values.size(); i += 2) {
                        if ("target".equals(a.values.get(i))) return true;
                        if ("method".equals(a.values.get(i))) targets = (List<?>) a.values.get(i + 1);
                    }
                    if (targets == null || targets.isEmpty()) return true;
                    for (Object key : targets)
                        if (conflict(source, members, remap.apply((String) key))) return true;
                } else if (a.desc.equals(MIXIN + "Shadow;") || a.desc.equals(MIXIN + "Unique;")) {
                    if (a.values != null) return true;
                } else return true;
                resolved = true;
            }
            if (!resolved && (method.access & (ACC_PRIVATE | ACC_SYNTHETIC)) == 0) return true;
        }
        return false;
    }

    private static boolean field(ClassNode source, Set<String> members, String selector) {
        if (selector == null) return true;
        String owner = "L" + source.name + ";";
        if (selector.startsWith(owner)) selector = selector.substring(owner.length());
        for (FieldNode field : source.fields)
            if (selector.equals(field.name) || selector.equals(field.name + ":" + field.desc))
                return members.contains(field.name + field.desc);
        return true;
    }

    private static boolean conflict(ClassNode source, Set<String> members, String selector) {
        if (selector == null) return true;
        String owner = "L" + source.name + ";";
        if (selector.startsWith(owner)) selector = selector.substring(owner.length());
        boolean found = false;
        for (MethodNode method : source.methods) {
            String key = method.name + method.desc;
            if (!selector.equals(key) && !selector.equals(method.name)) continue;
            if (members.contains(key)) return true;
            found = true;
        }
        return !found;
    }
}
