package schema;

import axial.runtime.Atlas;
import java.lang.invoke.*;
import java.nio.*;
import java.util.List;

interface Name {}
interface Texture {}
interface Format {}
interface View { Texture texture(); }
abstract class Memory { static native IntBuffer memIntBuffer(long address, int size); }
class Frame { Frame(int width, int height) {} }
class Bitmap implements AutoCloseable {
    Bitmap(int width, int height, boolean zero) {}
    native int width();
    native int height();
    native long address();
    native Format format();
    public native void close();
}
class Contents {
    Contents(Name name, Frame size, Bitmap image) {}
    native int width();
    native int height();
    native void upload(Texture target, int level);
}
interface Sprite {
    boolean animated();
    Contents contents();
    void describe(ByteBuffer blocks, int offset, int level, int width, int height, int size);
}

abstract class Upload {
    private Name name;
    private List<Sprite> sprites;
    private View[] views;
    private int width, height;

    /**
     * Fills the atlas from contents of its own size, which upload like those of any sprite.
     */
    boolean axial$compose() {
        VarHandle levels;
        try {
            levels = MethodHandles.privateLookupIn(Contents.class, MethodHandles.lookup()).findVarHandle(Contents.class, "Contents.levels", Bitmap[].class);
        } catch (ReflectiveOperationException | SecurityException unavailable) {
            return false;
        }
        var blocks = Atlas.blocks(views.length, width, height);
        if (blocks == null) return false;
        var images = new Bitmap[views.length];
        var pixels = new IntBuffer[views.length];
        var blank = new Bitmap(1, 1, true);
        try {
            for (int level = 0; level < images.length; level++) {
                images[level] = new Bitmap(width >> level, height >> level, true);
                pixels[level] = Memory.memIntBuffer(images[level].address(), (width >> level) * (height >> level));
            }
            for (var sprite : sprites) {
                if (sprite.animated()) continue;
                var contents = sprite.contents();
                var sources = (Bitmap[]) levels.get(contents);
                if (sources.length < images.length) return false;
                sprite.describe(blocks, 0, images.length - 1, width, height, Atlas.BLOCK);
                for (int level = 0; level < images.length; level++) {
                    var source = sources[level];
                    int w = source.width(), h = source.height();
                    if (source.format() != blank.format() || w != contents.width() >> level || h != contents.height() >> level
                            || !Atlas.place(blocks, level, Memory.memIntBuffer(source.address(), w * h), w, h,
                                pixels[level], width >> level, height >> level)) return false;
                }
            }
            var whole = new Contents(name, new Frame(width, height), blank);
            levels.set(whole, images);
            for (int level = 0; level < images.length; level++) whole.upload(views[0].texture(), level);
            return true;
        } finally {
            blank.close();
            for (var image : images) if (image != null) image.close();
        }
    }
}
