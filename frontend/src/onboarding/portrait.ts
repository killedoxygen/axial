import { loadSkinBitmap } from '../accounts/skin-textures';

export interface Pixel {
  color: string;
  tone: string;
}

/** Composite the two front layers before measuring each pixel's place in the theme's neutral range. */
export async function readPortrait(src: string): Promise<Pixel[]> {
  const bitmap = await loadSkinBitmap(src);
  try {
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 8;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('Cannot read the skin texture.');
    ctx.imageSmoothingEnabled = false;
    const side = bitmap.width / 8;
    for (const x of [side, 5 * side]) ctx.drawImage(bitmap, x, side, side, side, 0, 0, 8, 8);
    const rgba = ctx.getImageData(0, 0, 8, 8).data;
    const pixels = Array.from({ length: 64 }, (_, i) => {
      const [r, g, b] = rgba.subarray(i * 4, i * 4 + 3);
      return { color: `rgb(${r} ${g} ${b})`, light: Math.sqrt(0.2126 * r * r + 0.7152 * g * g + 0.0722 * b * b) };
    });
    const levels = pixels.map((pixel) => pixel.light);
    const low = Math.min(...levels);
    const range = Math.max(...levels) - low || 1;
    return pixels.map(({ color, light }) => ({
      color,
      tone: `color-mix(in oklab, var(--fill-3) ${Math.round(9 + ((light - low) / range) * 91)}%, var(--bg))`,
    }));
  } finally {
    bitmap.close();
  }
}
