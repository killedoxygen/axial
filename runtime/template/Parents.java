package schema;

import java.util.*;

final class Model {
    Model parent;
    boolean valid;
}

final class Parents {
    static void propagateValidity(List<Model> pending) {
        var seen = new IdentityHashMap<Model, Boolean>();
        var path = new ArrayList<Model>();
        // Discovery normally enqueues children first. A second visit to an
        // unresolved node means the parent chain ends in a cycle.
        next:
        for (int i = pending.size() - 1; i >= 0; i--) {
            Model model = pending.get(i);
            if (model.valid) continue;
            path.clear();
            for (Model node = model; !node.valid; node = node.parent) {
                if (seen.put(node, true) != null) continue next;
                path.add(node);
            }
            for (Model node : path) node.valid = true;
        }
        int keep = 0;
        for (Model model : pending) if (!model.valid) pending.set(keep++, model);
        pending.subList(keep, pending.size()).clear();
    }
}
