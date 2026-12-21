package schema;

import axial.runtime.Coverage;

abstract class Image {
    abstract int getWidth();
    abstract int getHeight();
    abstract int getPixel(int x, int y);
}

final class Cutout {
    static float coverage(Image image, float cutoff, float scale) {
        int width = image.getWidth() - 1, height = image.getHeight() - 1;
        float coverage = 0;
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                coverage += Coverage.quad(image.getPixel(x, y), image.getPixel(x + 1, y),
                    image.getPixel(x, y + 1), image.getPixel(x + 1, y + 1), cutoff, scale);
            }
        }
        return coverage / (width * height);
    }
}
