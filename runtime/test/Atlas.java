package axial.test;

import com.mojang.blaze3d.platform.NativeImage;
import com.mojang.blaze3d.platform.TextureUtil;
import com.mojang.blaze3d.platform.Transparency;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HexFormat;
import java.util.Random;
import net.minecraft.client.renderer.texture.MipmapGenerator;
import net.minecraft.client.renderer.texture.MipmapStrategy;
import net.minecraft.resources.Identifier;

/** Exercise the real mipmap pipeline with binary, translucent and noisy inputs. */
public final class Atlas {
    public static void main(String[] args) throws Exception {
        var random = new Random(139);
        var digest = MessageDigest.getInstance("SHA-256");
        var id = Identifier.parse("axial:coverage");
        checkSourceColors(id);
        int pixels = 0;
        for (var strategy : MipmapStrategy.values()) {
            for (int sample = 0; sample < 256; sample++) {
                try (var source = new NativeImage(32, 32, true)) {
                    for (int y = 0; y < 32; y++) {
                        for (int x = 0; x < 32; x++) {
                            int alpha = switch (sample % 5) {
                                case 0 -> 255;
                                case 1 -> 0;
                                case 2 -> x < sample % 32 ? 255 : 0;
                                case 3 -> random.nextBoolean() ? 255 : 0;
                                default -> random.nextInt(256);
                            };
                            source.setPixel(x, y, alpha << 24 | random.nextInt(1 << 24));
                        }
                    }
                    var levels = MipmapGenerator.generateMipLevels(id, new NativeImage[]{source}, 5,
                        strategy, 0, Transparency.TRANSPARENT);
                    for (int i = 1; i < levels.length; i++) {
                        try (var level = levels[i]) {
                            for (int y = 0; y < level.getHeight(); y++) {
                                for (int x = 0; x < level.getWidth(); x++) {
                                    int pixel = level.getPixel(x, y);
                                    for (int k = 0; k < 32; k += 8) digest.update((byte) (pixel >>> k));
                                    pixels++;
                                }
                            }
                        }
                    }
                }
            }
        }
        System.out.println("Pixels " + pixels + " " + HexFormat.of().formatHex(digest.digest()));
    }

    private static void checkSourceColors(Identifier id) {
        var random = new Random(211);
        for (int w : new int[]{1, 7, 32, 127}) {
            for (int h : new int[]{1, 9, 64}) {
                for (int density = 0; density <= 16; density++) {
                    try (var source = new NativeImage(w, h, true); var expected = new NativeImage(w, h, true)) {
                        for (int y = 0; y < h; y++) {
                            for (int x = 0; x < w; x++) {
                                int alpha = random.nextInt(16) < density ? 1 + random.nextInt(255) : 0;
                                int pixel = alpha << 24 | random.nextInt(1 << 24);
                                source.setPixel(x, y, pixel);
                                expected.setPixel(x, y, pixel);
                            }
                        }
                        TextureUtil.solidify(expected);
                        MipmapGenerator.generateMipLevels(id, new NativeImage[]{source}, 0,
                            MipmapStrategy.CUTOUT, 0, Transparency.TRANSPARENT);
                        if (!Arrays.equals(expected.getPixelsABGR(), source.getPixelsABGR())) {
                            throw new AssertionError("Source colors changed at " + w + "x" + h);
                        }
                    }
                }
            }
        }
    }
}
