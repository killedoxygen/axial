package axial;

import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.ClassWriter;
import static org.objectweb.asm.Opcodes.ASM9;

/** One visitor per pinned class. The bridge discards incomplete edits. */
abstract class Adapter extends ClassVisitor {
    final String name;
    final Target game;
    final Target.Hook hook;
    int edits;

    static Adapter forClass(ClassWriter output, String name, Target game, Target.Hook hook) {
        switch (hook) {
            case NEIGHBORS: case REGISTRY: case WALL: case FACE_TEST: case GEOMETRY: case TRANSITIONS:
                return new Registry(output, name, game, hook);
            case ENTRY: case LOAD: case CLIENT: case FONT: case UNIHEX: case TEXTURE: case RESOURCE:
                return new Loading(output, name, game, hook);
            case PACK: case FACES:
                return new Resources(output, name, game, hook);
            case BAKERY: case SELECTOR: case ROOTS: case PARENTS: case QUADS:
                return new Baking(output, name, game, hook);
            default:
                return new Hooks(output, name, game, hook);
        }
    }

    Adapter(ClassWriter output, String name, Target game, Target.Hook hook) {
        super(ASM9, output);
        this.name = name;
        this.game = game;
        this.hook = hook;
    }

    abstract boolean complete();
}
