import assert from 'node:assert/strict';
import test from 'node:test';
import { buildTheme, PRESET_HUES } from '../src/app/tokens';
import { assign, draw } from '../src/vista/posters';
import { Print } from '../src/vista/print';

test('even identical creation colors get a full set of landscapes before repeating', () => {
  const library = Array.from({ length: 200 }, (_, i) => ({
    id: 'world-' + i,
    created_at: new Date(i * 1000).toISOString(),
    art_seed: 7,
  }));
  const all = assign(library);
  assert.deepEqual(assign([...library].reverse()), all);
  assert.deepEqual([...assign(library.slice(0, 23))], [...all].slice(0, 23));
  const assignments = [...all.values()];
  assert.equal(new Set(assignments.map((item) => item.slot)).size, 200);
  for (let i = 0; i < 50; i++) {
    assert.ok(assignments[i].slot < 50);
    assert.equal(assignments[i + 50].slot, assignments[i].slot + 50);
    assert.notEqual(assignments[i + 50].seed, assignments[i].seed);
  }
  for (let i = 0; i <= assignments.length - 5; i++) {
    const group = assignments.slice(i, i + 5).map(({ slot }) => slot % 50);
    const families = group.map((slot) => (slot < 30 ? Math.floor(slot / 6) : Math.floor((slot - 30) / 4)));
    assert.equal(new Set(families).size, 5);
    if (i % 5 === 0) assert.equal(group.filter((slot) => slot >= 30).length, 2);
  }
});

class Gradient {
  readonly stops: [number, string][] = [];
  constructor(readonly coordinates: number[]) {}
  addColorStop(at: number, color: string): void {
    this.stops.push([at, color]);
  }
}

// Keep viewport transforms separate so a resize cannot silently reroll the drawing.
function canvas(width: number, height: number, obstacle?: number) {
  const marks: unknown[] = [];
  const suns: number[] = [];
  const paths: Path2D[] = [];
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
    save() {},
    restore() {},
    translate(x: number, y: number) {
      marks.push([x, y]);
    },
    scale(x: number, y: number) {
      marks.push([x, y]);
    },
    fill(path: Path2D) {
      paths.push(path);
      marks.push([this.fillStyle, path]);
    },
    fillRect(...rect: number[]) {
      if (this.globalCompositeOperation === 'destination-over' && rect[2] === rect[3]) suns.push(rect[2]);
      marks.push([this.fillStyle, ...rect.map((n) => n.toFixed(5))]);
    },
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D, marks, suns, paths };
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

  await t.test('roots follow both slopes and are covered by the same ground contour', () => {
    const { ctx, marks } = canvas(500, 500);
    const p = new Print(ctx, 1);
    p.bank(
      '#312036',
      [
        [-50, 10],
        [0, 30],
        [50, 10],
      ],
      (ground) => {
        for (const x of [-50, -25, 0, 10, 50]) {
          p.block('#577137', x, ground(x) - 40, 4, 40);
        }
      },
    );
    const bases = marks.slice(0, 5).map((mark) => {
      const [, , top, , height] = mark as string[];
      return Number(top) + Number(height);
    });
    assert.deepEqual(bases, [15, 25, 35, 31, 15]);
    assert.deepEqual(marks[marks.length - 1], ['#312036', new Path2D('M-50 10L0 30L50 10V750H-50Z')]);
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
      p.sky('#257590', '#ffd18a', '#ffdead', '#fff2ab', 100, 100, 80);
      p.finish();
      assert.deepEqual(suns, expected);
      assert.ok((marks[marks.length - 1] as unknown[])[0] instanceof Gradient);
      assert.equal(ctx.globalCompositeOperation, 'source-over');
    }
  });

  await t.test('Home and instance pages retain the same drawing at different scales', () => {
    const prints = new Set<string>();
    const landscapes = new Set<string>();
    const theme = buildTheme();
    for (let slot = 0; slot < 350; slot++) {
      const home = canvas(1350, 516);
      const header = canvas(1550, 288);
      const poster = { seed: 0xabcdef, slot };
      draw(home.ctx, poster, 1350, 516, theme);
      draw(header.ctx, poster, 1550, 288, theme);
      assert.deepEqual(header.marks, home.marks);
      const print = JSON.stringify(home.marks);
      assert.doesNotMatch(print, /NaN|Infinity|undefined/);
      if (slot < 50) landscapes.add(JSON.stringify(home.paths));
      prints.add(print);
    }
    assert.equal(landscapes.size, 50);
    assert.equal(prints.size, 350);
  });

  function render(slot: number, hue: number, vibrancy = 100, seed = 438003221) {
    const { ctx, marks } = canvas(1350, 516);
    draw(ctx, { slot, seed }, 1350, 516, buildTheme({ hue, vibrancy }));
    const colors = new Set<string>();
    const drawing = JSON.stringify(marks, (_, value) => {
      if (typeof value !== 'string' || !value.startsWith('#')) return value;
      assert.match(value, /^#[0-9a-f]{6}([0-9a-f]{2})?$/);
      colors.add(value);
      return value.slice(7); // Opacity affects layering and the space reserved for the sun.
    });
    return { drawing, colors };
  }

  await t.test('every biome responds to all presets without moving or changing the opacity of a mark', () => {
    const hues = Object.values(PRESET_HUES);
    for (const seed of [0, 438003221]) {
      for (let slot = 0; slot < 50; slot++) {
        const original = render(slot, 0, 0, seed);
        const palettes = new Set([JSON.stringify([...original.colors])]);
        for (const hue of hues) {
          const { drawing, colors } = render(slot, hue, 100, seed);
          assert.equal(drawing, original.drawing, 'Changed drawing for slot ' + slot);
          palettes.add(JSON.stringify([...colors]));
        }
        assert.equal(palettes.size, hues.length + 1, 'Missing lighting for slot ' + slot);
      }
    }
  });

  await t.test('custom lighting wraps, fades to the original print and applies to later editions', () => {
    for (const slot of [0, 7, 22, 50, 173, 349]) {
      const base = render(slot, 15, 0);
      assert.deepEqual(render(slot, 268, 0), base);
      assert.deepEqual(render(slot, 0), render(slot, 360));
      assert.deepEqual(render(slot, -0.5), render(slot, 359.5));
      const custom = render(slot, 243.875, 62.25);
      assert.equal(custom.drawing, base.drawing);
      assert.notDeepEqual(custom.colors, base.colors);
      assert.notDeepEqual(custom.colors, render(slot, 243.875).colors);
      assert.notDeepEqual(custom.colors, render(slot, 15, 62.25).colors);
      assert.deepEqual(render(slot, 243.875, 62.25), custom);
    }
  });

  await t.test('the sky picks up End light while sunlit sandstone and lava keep their inks', () => {
    const original = render(0, PRESET_HUES.end, 0);
    const lit = render(0, PRESET_HUES.end);
    assert.ok(original.colors.has('#327588'));
    assert.ok(lit.colors.has('#3d458a'));
    assert.ok(lit.colors.has('#ffd5a0'));
    for (const color of ['#ff7133', '#fff2ad']) assert.ok(lit.colors.has(color));
    const lava = render(18, PRESET_HUES.deepslate);
    for (const color of ['#ffcf3b', '#e7351d', '#fff281']) assert.ok(lava.colors.has(color));
  });
});
