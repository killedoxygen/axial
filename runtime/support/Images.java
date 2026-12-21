package axial.runtime;

import java.awt.image.BufferedImage;
import java.io.*;
import javax.imageio.ImageIO;
import javax.imageio.stream.MemoryCacheImageInputStream;

/** Keep the source stream caller-owned and leave unrelated ImageIO providers alone. */
public final class Images {
    public static BufferedImage read(InputStream source) throws IOException {
        MemoryCacheImageInputStream input = new MemoryCacheImageInputStream(source);
        BufferedImage image = ImageIO.read(input);
        if (image == null) input.close();
        return image;
    }
}
