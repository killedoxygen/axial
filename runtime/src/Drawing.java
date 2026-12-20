package axial;

import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;

/** Each generated canvas borrows the live context for one menu callback. */
abstract class Drawing implements Minecraft.Canvas {
    Object screen, graphics, font;

    static Drawing create(ClassLoader loader) throws ReflectiveOperationException {
        Target game = Minecraft.current().target;
        if (game.wrapper) return new Legacy(loader, game.screen);
        return Class.forName(game.screen.adapter(), false, loader).asSubclass(Drawing.class)
            .getDeclaredConstructor().newInstance();
    }

    final void draw(Menu menu, Object screen, Object graphics, Object font, int x, int y) throws Throwable {
        this.screen = screen;
        this.graphics = graphics;
        this.font = font;
        try {
            menu.render(this, x, y);
        } finally {
            this.screen = this.graphics = this.font = null;
        }
    }

    // LaunchWrapper isolates the game from the agent's defining loader.
    private static final class Legacy extends Drawing {
        private final MethodHandle fill, text;

        Legacy(ClassLoader loader, Target.Screen api) throws ReflectiveOperationException {
            Class<?> owner = Class.forName(api.owner.replace('/', '.'), false, loader);
            Class<?> font = Class.forName(api.font.replace('/', '.'), false, loader);
            java.lang.reflect.Method box = owner.getDeclaredMethod(api.fill,
                int.class, int.class, int.class, int.class, int.class);
            box.setAccessible(true);
            MethodHandle call = MethodHandles.lookup().unreflect(box);
            fill = call.type().parameterCount() == 5 ? MethodHandles.dropArguments(call, 0, Object.class) : call;
            text = MethodHandles.lookup().unreflect(owner.getDeclaredMethod(api.text,
                font, String.class, int.class, int.class, int.class));
        }

        @Override public void fill(int left, int top, int right, int bottom, int color) throws Throwable {
            fill.invoke(screen, left, top, right, bottom, color);
        }

        @Override public void text(String label, int x, int y, int color) throws Throwable {
            text.invoke(screen, font, label, x, y, color);
        }
    }
}
