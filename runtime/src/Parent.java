package axial;

import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.List;

/** Template for ModelDiscovery. Only the two fields are bound to the game's model wrapper. */
final class Parent {
    Parent parent;
    boolean valid;

    Parent(Parent parent) {
        this.parent = parent;
    }

    static void validate(List<Parent> pending) {
        IdentityHashMap<Parent, Boolean> seen = null;
        List<Parent> path = null;
        // Discovery usually queues children before parents. Walk backwards so
        // the common case only reads and writes flags, with no scratch storage.
        nextModel:
        for (int i = pending.size() - 1; i >= 0; i--) {
            Parent model = pending.get(i);
            Parent node = model.parent;
            if (!node.valid) {
                if (seen == null) {
                    seen = new IdentityHashMap<>();
                    path = new ArrayList<>();
                }
                path.clear();
                do {
                    // A previously visited, still-invalid parent leads into a cycle.
                    if (seen.put(node, Boolean.TRUE) != null) continue nextModel;
                    path.add(node);
                    node = node.parent;
                } while (!node.valid);
                for (int j = path.size() - 1; j >= 0; j--) path.get(j).valid = true;
            }
            model.valid = true;
        }
    }
}
