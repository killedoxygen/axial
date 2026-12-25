import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import test from 'node:test';
import vm from 'node:vm';

import { loadSource } from './source';
import { Sound } from '../src/app/sound';
import { playAccent, playCue, playKey } from '../src/onboarding/feedback';
import * as skinThree from '../src/accounts/three';

test('concurrent skin renderer loads share one promise and a failed load permits retry', async () => {
  const filename = resolve('src/accounts/skin-three-loader.ts');
  const ts: typeof import('typescript') = createRequire(resolve('package.json'))('typescript');
  const output = ts.transpileModule(await readFile(filename, 'utf8'), {
    fileName: filename,
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
  });
  const exports = {} as typeof import('../src/accounts/skin-three-loader');
  const failure = new Error('Skin renderer chunk unavailable');
  let attempts = 0;
  vm.runInNewContext(
    output.outputText,
    {
      exports,
      require(id: string) {
        assert.equal(id, './three');
        if (++attempts === 1) throw failure;
        return skinThree;
      },
    },
    { filename },
  );
  const first = exports.loadThree();
  assert.equal(exports.loadThree(), first);
  await assert.rejects(first, (error: unknown) => error === failure);
  assert.equal(attempts, 1);

  const retry = exports.loadThree();
  assert.notEqual(retry, first);
  assert.equal(exports.loadThree(), retry);
  assert.equal(await retry, skinThree);
  assert.equal(exports.loadThree(), retry);
  assert.equal(attempts, 2);
});

test('launch success prefers the retained celebration sprite and falls back to its oscillator sequence', () => {
  const originalEnabled = Sound.enabled;
  const originalActivate = Sound.activate;
  const originalPlaySprite = Sound.playSprite;
  const originalSequence = Sound.sequence;
  const spriteCalls: string[] = [];
  const sequences: unknown[][] = [];
  try {
    Sound.enabled = true;
    Sound.activate = () => {};
    Sound.playSprite = (name) => {
      spriteCalls.push(name);
      return true;
    };
    Sound.sequence = (notes) => sequences.push(notes);
    Sound.ui('launchSuccess');
    assert.deepEqual(spriteCalls, ['celebration']);
    assert.deepEqual([...sequences], []);

    Sound.playSprite = (name) => {
      spriteCalls.push(name);
      return false;
    };
    Sound.ui('launchSuccess');
    assert.deepEqual(spriteCalls, ['celebration', 'celebration']);
    const fallbackNotes = sequences[0] as unknown[] | undefined;
    assert.ok(fallbackNotes);
    assert.ok(fallbackNotes.length >= 4);
  } finally {
    Sound.enabled = originalEnabled;
    Sound.activate = originalActivate;
    Sound.playSprite = originalPlaySprite;
    Sound.sequence = originalSequence;
  }
});

test('onboarding combines the front and hat pixels, keeps a readable neutral range and releases the skin', async () => {
  const rgba = new Uint8ClampedArray(8 * 8 * 4);
  const layers: number[][] = [];
  let closed = 0;
  const bitmap = { width: 64, close: () => closed++ };
  const ctx = {
    drawImage(image: unknown, ...bounds: number[]) {
      assert.equal(image, bitmap);
      layers.push(bounds);
    },
    getImageData: () => ({ data: rgba }),
  };
  const { readPortrait } = loadSource<typeof import('../src/onboarding/portrait')>(
    'onboarding/portrait.ts',
    { 'accounts/skin-textures': { loadSkinBitmap: async () => bitmap } },
    { document: { createElement: () => ({ getContext: () => ctx }) } },
  );
  rgba.set([210, 94, 40, 255], 4);
  const pixels = await readPortrait('skin.png');
  assert.deepEqual(layers, [
    [8, 8, 8, 8, 0, 0, 8, 8],
    [40, 8, 8, 8, 0, 0, 8, 8],
  ]);
  assert.equal(pixels.length, 64);
  assert.equal(pixels[1].color, 'rgb(210 94 40)');
  assert.notEqual(pixels[0].tone, pixels[1].tone);
  rgba.fill(255);
  const flat = await readPortrait('solid.png');
  assert.ok(flat.every((pixel) => pixel.tone === flat[0].tone && !pixel.tone.includes('NaN')));
  ctx.getImageData = () => {
    throw new Error('Unreadable texture');
  };
  await assert.rejects(readPortrait('unreadable.png'), /Unreadable texture/);
  assert.equal(closed, 3);
});

test('onboarding respects mute, varies keystrokes and releases the last cue gradually', () => {
  const { enabled, activate, ctx, playBuffer } = Sound;
  const clips: { samples: Float32Array; rate: number }[] = [];
  try {
    Sound.activate = () => {};
    Sound.ctx = {
      createBuffer: (channels: number, length: number, sampleRate: number) => {
        assert.equal(channels, 1);
        const samples = new Float32Array(length);
        return { sampleRate, getChannelData: () => samples };
      },
    } as unknown as AudioContext;
    Sound.playBuffer = (buffer, { playbackRate = 1, volume = 1 } = {}) => {
      assert.ok(buffer);
      clips.push({ samples: buffer.getChannelData(0).map((v) => v * volume), rate: buffer.sampleRate * playbackRate });
      return true;
    };
    Sound.enabled = false;
    playAccent(140);
    playKey(false);
    for (const action of ['press', 'tap', 'skin', 'home'] as const) playCue(action);
    assert.equal(clips.length, 0);

    Sound.enabled = true;
    playAccent(0);
    playAccent(360);
    for (const action of ['press', 'tap', 'skin', 'home'] as const) playCue(action);
    playKey(false);
    playKey(true);
    assert.equal(clips.length, 8);
    assert.ok(clips[6].rate > clips[7].rate);
    const peak = (clip: (typeof clips)[number]) => clip.samples.reduce((a, v) => Math.max(a, Math.abs(v)), 0);
    assert.ok(peak(clips[6]) < peak(clips[2]));
    assert.ok(clips[0].rate < clips[1].rate);
    for (const { samples, rate } of clips) {
      assert.ok(samples.every((v) => Math.abs(v) <= 1));
      assert.ok(samples.some((v) => Math.abs(v) > 0.005));
      assert.ok(samples.subarray(-rate * 0.04).every((v) => Math.abs(v) < 0.001));
    }
    const { samples, rate } = clips[5];
    assert.ok(samples.subarray(0, rate * 0.01).every((v) => Math.abs(v) < 0.001));
    assert.ok(samples.subarray(rate).some((v) => Math.abs(v) > 0.001));
  } finally {
    Object.assign(Sound, { enabled, activate, ctx, playBuffer });
  }
});

test('scripted transitions keep the same duration with minified CSS times', () => {
  let duration = '420ms';
  const { glideTiming } = loadSource<typeof import('../src/ui/motion')>(
    'ui/motion.ts',
    {},
    {
      document: { documentElement: {} },
      getComputedStyle: () => ({
        getPropertyValue: (key: string) => (key === '--ease-glide' ? ' ease-out ' : duration),
      }),
    },
  );
  assert.equal(glideTiming('--t-size').duration, 420);
  duration = ' .42s ';
  assert.equal(glideTiming('--t-size').duration, 420);
  duration = '.34s';
  assert.equal(glideTiming('--t-move').duration, 340);
  assert.equal(glideTiming('--t-move').easing, 'ease-out');
});
