import assert from 'node:assert/strict';
import test from 'node:test';
import { PRESET_HUES } from '../src/app/tokens';
import { homes } from '../src/vista/giants';
import { assign, draw } from '../src/vista/posters';
import { Print } from '../src/vista/print';

test('every instance gets a giant of its own, and keeps it when another is deleted', () => {
  const library = Array.from({ length: 200 }, (_, i) => ({
    id: 'world-' + i,
    created_at: new Date(i * 1000).toISOString(),
    art_seed: 7,
  }));
  const all = assign(library);
  assert.deepEqual(assign([...library].reverse()), all);
  assert.deepEqual([...assign(library.slice(0, 23))], [...all].slice(0, 23));
  const slots = [...all.values()].map(({ slot }) => slot);
  assert.equal(new Set(slots.slice(0, 12).map((slot) => homes[slot].name)).size, 12);
  assert.equal(new Set(slots.slice(0, homes.length)).size, homes.length);
  assert.equal(new Set([...all.values()].map(({ slot, seed }) => slot + ':' + seed)).size, 200);

  const few = library.slice(0, 8);
  const before = assign(few);
  let moved = 0;
  for (const gone of few) {
    for (const [id, { slot }] of assign(few.filter((instance) => instance !== gone))) {
      if (slot !== before.get(id)?.slot) moved++;
    }
  }
  assert.ok(moved <= 14, `${moved} of 56 pictures changed`);
});

class Gradient {
  readonly stops: [number, string][] = [];
  constructor(readonly coordinates: number[]) {}
  addColorStop(at: number, color: string): void {
    this.stops.push([at, color]);
  }
}

// Recorded apart from the marks, so that a resize can be told from another drawing.
function canvas(width: number, height: number, obstacle?: number) {
  const marks: unknown[] = [];
  const suns: number[] = [];
  let frame = [1, 0, 0, 1, 0, 0];
  const ctx = {
    canvas: { width, height, ownerDocument: { createElement: () => ({ getContext: () => null }) } },
    globalCompositeOperation: 'source-over',
    fillStyle: '' as string | Gradient,
    resetTransform() {},
    clearRect() {},
    setTransform(...args: number[]) {
      frame = args;
    },
    getTransform() {
      return { a: frame[0], d: frame[3], e: frame[4], f: frame[5] };
    },
    getImageData(left: number, top: number, w: number, h: number) {
      if (obstacle === -1) throw Error('Readback unavailable');
      const data = new Uint8ClampedArray(w * h * 4);
      if (obstacle !== undefined) data[((100 - top) * w + obstacle - left) * 4 + 3] = 255;
      return { data };
    },
    createLinearGradient(...args: number[]) {
      return new Gradient(args);
    },
    rotate(angle: number) {
      marks.push([angle]);
    },
    save() {},
    restore() {},
    translate(x: number, y: number) {
      marks.push([x, y]);
    },
    scale(x: number, y: number) {
      marks.push([x, y]);
    },
    fill(path: Path2D) {
      marks.push([this.fillStyle, path]);
    },
    fillRect(...rect: number[]) {
      if (this.globalCompositeOperation === 'destination-over' && rect[2] === rect[3]) suns.push(rect[2]);
      marks.push([this.fillStyle, ...rect.map((n) => n.toFixed(5))]);
    },
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D, marks, suns };
}

test('instance posters', async (t) => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'Path2D');
  Object.defineProperty(globalThis, 'Path2D', {
    configurable: true,
    value: class {
      constructor(readonly path: string) {}
    },
  });
  t.after(() => {
    if (original) Object.defineProperty(globalThis, 'Path2D', original);
    else Reflect.deleteProperty(globalThis, 'Path2D');
  });

  await t.test('sun leaves clear sky at the edge of a branch, or stays hidden', () => {
    for (const [x, expected] of [
      [undefined, [80]],
      [141, [62]],
      [108, []],
      [-1, []],
    ] as const) {
      const { ctx, marks, suns } = canvas(500, 500, x);
      const p = new Print(ctx, 1);
      p.behind(() => p.sky(['#257590', '#ffd18a'], '#ffdead', '#fff2ab', [100, 100], 80));
      assert.deepEqual(suns, expected);
      assert.ok((marks[marks.length - 1] as unknown[])[0] instanceof Gradient);
      assert.equal(ctx.globalCompositeOperation, 'source-over');
    }
  });

  await t.test('Home and instance pages retain the same drawing at different scales', () => {
    const prints = new Set<string>();
    for (let slot = 0; slot < homes.length; slot++) {
      for (const seed of [1, 0xabcdef, 438003221]) {
        const home = canvas(1350, 516);
        const header = canvas(1550, 288);
        draw(home.ctx, { seed, slot }, 1350, 516, 140);
        draw(header.ctx, { seed, slot }, 1550, 288, 140);
        assert.deepEqual(header.marks, home.marks);
        const print = JSON.stringify(home.marks);
        assert.doesNotMatch(print, /NaN|Infinity|undefined/);
        prints.add(print);
      }
    }
    assert.equal(prints.size, homes.length * 3);
  });

  function render(slot: number, hue?: number, seed = 438003221) {
    const { ctx, marks } = canvas(1350, 516);
    draw(ctx, { slot, seed }, 1350, 516, hue);
    const colors = new Set<string>();
    const drawing = JSON.stringify(marks, (_, value) => {
      if (typeof value !== 'string' || !value.startsWith('#')) return value;
      assert.match(value, /^#[0-9a-f]{6}([0-9a-f]{2})?$/);
      colors.add(value);
      return value.slice(7); // Opacity affects layering and the space reserved for the sun.
    });
    return { drawing, colors };
  }

  await t.test('every place responds to all presets without moving or changing the opacity of a mark', () => {
    const hues = Object.values(PRESET_HUES);
    for (const seed of [0, 438003221]) {
      for (let slot = 0; slot < homes.length; slot++) {
        const original = render(slot, undefined, seed);
        const palettes = new Set([JSON.stringify([...original.colors])]);
        for (const hue of hues) {
          const { drawing, colors } = render(slot, hue, seed);
          assert.equal(drawing, original.drawing, 'Changed drawing for slot ' + slot);
          palettes.add(JSON.stringify([...colors]));
        }
        assert.equal(palettes.size, hues.length + 1, 'Missing lighting for slot ' + slot);
      }
    }
  });

  await t.test('custom lighting wraps', () => {
    for (const slot of [0, 7, 22, 44]) {
      const base = render(slot);
      assert.deepEqual(render(slot, 0), render(slot, 360));
      assert.deepEqual(render(slot, -0.5), render(slot, 359.5));
      const custom = render(slot, 243.875);
      assert.equal(custom.drawing, base.drawing);
      assert.notDeepEqual(custom.colors, base.colors);
      assert.notDeepEqual(custom.colors, render(slot, 15).colors);
    }
  });
});
