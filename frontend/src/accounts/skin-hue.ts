import { useEffect, useRef, useState } from 'preact/hooks';
import { loadBitmap } from './skin-textures';

/** Where a skin's clothes are drawn: the body and the right arm, then the layer over them. */
const CLOTHES: Array<[number, number, number, number]> = [
  [16, 16, 40, 16],
  [16, 32, 40, 16],
];

const hues = new Map<string, number | null>();

/** The hue the clothes are mostly in, the strong colours counting most; null for a skin without colour. */
function hueOf(bitmap: ImageBitmap): number | null {
  const canvas = document.createElement('canvas');
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const context = canvas.getContext('2d', { willReadFrequently: true })!;
  context.drawImage(bitmap, 0, 0);
  let [a, b, seen] = [0, 0, 0];
  for (const [x, y, width, height] of CLOTHES) {
    const pixels = context.getImageData(x, y, width, height).data;
    for (let index = 0; index < pixels.length; index += 4) {
      if (pixels[index + 3]! < 128) continue;
      const [red, green, blue] = [0, 1, 2].map((channel) => (pixels[index + channel]! / 255) ** 2.2) as [
        number,
        number,
        number,
      ];
      const long = Math.cbrt(0.4122 * red + 0.5363 * green + 0.0514 * blue);
      const medium = Math.cbrt(0.2119 * red + 0.6807 * green + 0.1074 * blue);
      const short = Math.cbrt(0.0883 * red + 0.2817 * green + 0.63 * blue);
      const pixelA = 1.978 * long - 2.4286 * medium + 0.4506 * short;
      const pixelB = 0.0259 * long + 0.7828 * medium - 0.8087 * short;
      const chroma = Math.hypot(pixelA, pixelB);
      a += pixelA * chroma;
      b += pixelB * chroma;
      seen += 1;
    }
  }
  return Math.hypot(a, b) < seen * 0.0008 ? null : (Math.atan2(b, a) * 180) / Math.PI;
}

/** The hue of the tile a skin stands on, as an instance's tile takes its loader's. */
export function useSkinHue(src: string, identity: string): number | null {
  const [, redraw] = useState(0);
  useEffect(() => {
    if (hues.has(identity)) return undefined;
    let current = true;
    void loadBitmap(src, identity)
      .then((bitmap) => {
        hues.set(identity, hueOf(bitmap));
        bitmap.close();
        if (current) redraw((count) => count + 1);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [src, identity]);
  const last = useRef<number | null>(null);
  if (hues.has(identity)) last.current = hues.get(identity)!;
  return last.current;
}
