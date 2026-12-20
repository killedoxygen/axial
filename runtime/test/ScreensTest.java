package axial;

import java.nio.file.Path;
import org.objectweb.asm.tree.MethodNode;
import static org.objectweb.asm.Opcodes.ACC_PUBLIC;

public final class ScreensTest {
    static class Font {}
    static class Graphics {
        int boxes, labels;
        public void rect(int a, int b, int c, int d, int color) {
            assert a == 1 && b == 2 && c == 3 && d == 4 && color == 5;
            boxes++;
        }
        public void border(int a, int b, int c, int d, int color) { rect(a, b, c, d, color); }
        public void label(Font font, String text, int x, int y, int color, boolean shadow) {
            assert font != null && text.equals("Axial") && x == 6 && y == 7 && color == 8 && !shadow;
            labels++;
        }
    }

    static class WidthGraphics extends Graphics {
        public int width(Font font, String text, int x, int y, int color, boolean shadow) {
            label(font, text, x, y, color, shadow);
            return text.length();
        }
    }

    static class Gui {
        static final Graphics context = new Graphics();
        public static void rect(int a, int b, int c, int d, int color) { context.rect(a, b, c, d, color); }
        public void label(Font font, String text, int x, int y, int color) { context.label(font, text, x, y, color, false); }
        public static void rect(Graphics pose, int a, int b, int c, int d, int color) { pose.rect(a, b, c, d, color); }
        public void label(Graphics pose, Font font, String text, int x, int y, int color) {
            pose.label(font, text, x, y, color, false);
        }
        public static void write(Graphics pose, Font font, String text, int x, int y, int color) {
            pose.label(font, text, x, y, color, false);
        }
    }

    interface Paint { void paint(Graphics g, int x, int y, float ticks); }
    abstract static class Screen implements Paint { Font font; }
    static class Title extends Screen {
        public void paint(Graphics g, int x, int y, float ticks) {}
        public void background(Graphics g, int x, int y, float ticks) {}
    }
    static class Pause extends Screen {
        final boolean visible;
        Pause(boolean visible) { this.visible = visible; }
        public void paint(Graphics g, int x, int y, float ticks) {}
        public void background(Graphics g, int x, int y, float ticks) {}
    }

    public static void main(String[] args) throws Throwable {
        var root = Path.of(args[0]);
        var client = new Client(root);
        var title = client.read("axial/ScreensTest$Title");
        var pause = client.read("axial/ScreensTest$Pause");
        var screen = Screens.resolve(client, title, pause, false);
        assert screen.returns() == 1;
        assert screen.binding().equals("graphics,paint,axial/ScreensTest$Graphics,axial/ScreensTest$Graphics,"
            + "rect,label,axial/ScreensTest$Font,font,visible");

        exercise(root, screen.binding());
        exercise(root, screen.binding().replace("graphics,", "cursor,"));
        exercise(root, screen.binding().replace("graphics,", "graphics-int,")
            .replace("$Graphics", "$WidthGraphics").replace(",label,", ",width,"));
        String old = ",axial/ScreensTest$Gui,rect,label,axial/ScreensTest$Font,font";
        exercise(root, "classic,paint,-" + old);
        exercise(root, "pose,paint,axial/ScreensTest$Graphics" + old);
        exercise(root, "pose-static,paint,axial/ScreensTest$Graphics" + old.replace(",label,", ",write,"));

        var api = client.read("axial/ScreensTest$Paint");
        api.methods.add(new MethodNode(ACC_PUBLIC, "background", api.methods.getFirst().desc, null, null));
        reject(client, "screen callback");
        api.methods.removeLast();
        var drawing = client.read("axial/ScreensTest$Graphics");
        drawing.methods.add(new MethodNode(ACC_PUBLIC, "another", "(IIIII)V", null, null));
        reject(client, "rectangle");
        drawing.methods.removeLast();
        var label = drawing.methods.stream().filter(m -> m.name.equals("label")).findFirst().orElseThrow();
        label.access |= org.objectweb.asm.Opcodes.ACC_STATIC;
        reject(client, "drawing signature");
        drawing.methods.remove(label);
        reject(client, "text method");
    }

    private static void exercise(Path root, String binding) throws Throwable {
        var spec = new Target.Screen(binding.split(","));
        Canvas.emit(spec, root);
        var canvas = Class.forName(spec.adapter()).asSubclass(Drawing.class).getDeclaredConstructor().newInstance();
        var context = spec.classic ? Gui.context : new WidthGraphics();
        canvas.screen = new Gui();
        canvas.graphics = context;
        canvas.font = new Font();
        canvas.fill(1, 2, 3, 4, 5);
        canvas.text("Axial", 6, 7, 8);
        assert context.boxes == 1 && context.labels == 1;
    }

    private static void reject(Client client, String role) throws Exception {
        try {
            Screens.resolve(client, client.read("axial/ScreensTest$Title"), client.read("axial/ScreensTest$Pause"), false);
            throw new AssertionError("Accepted invalid " + role);
        } catch (IllegalArgumentException expected) {
            assert expected.getMessage().contains(role) : expected;
        }
    }
}
