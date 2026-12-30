package schema;

import axial.runtime.Shapes;
import java.util.ArrayList;

class Shape {}

/** A block state that works out its shape when something first asks. */
class Shaped {
    private Shape shape;
    private boolean axial$open;

    static native Shape axial$create(Shaped state);

    static native boolean axial$waits(Shaped state);

    static Shape axial$first(Shaped state) { return axial$waits(state) ? null : axial$create(state); }

    static Shape axial$shape(Shaped state) {
        Shape known = state.shape;
        return known != null || !state.axial$open ? known : axial$build(state);
    }

    /**
     * The record asks the state itself. During that, the state answers without one, as it does in the game. Java copies
     * a method of up to 35 bytes into each caller, however rarely it runs. This one is longer, because nearly every
     * caller finds a known shape.
     */
    static Shape axial$build(Shaped state) {
        ArrayList<Object> building = Shapes.building();
        for (int i = building.size(); --i >= 0;) if (building.get(i) == state) return null;
        building.add(state);
        try {
            return state.shape = axial$create(state);
        } finally {
            building.remove(building.size() - 1);
        }
    }
}

/** 0: no, 1: yes, 2: not known yet. */
class Solid extends Shaped {
    private boolean axial$open;
    private byte axial$solid;

    native boolean calculateSolid();

    static boolean axial$isSolid(Solid state) {
        byte known = state.axial$solid;
        if (known < 2) return known == 1;
        boolean building = axial$shape(state) == null && state.axial$open;
        boolean solid = state.calculateSolid();
        if (!building) state.axial$solid = (byte) (solid ? 1 : 0);
        return solid;
    }
}
