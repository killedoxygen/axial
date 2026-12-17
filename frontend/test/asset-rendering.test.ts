import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import test from 'node:test';
import vm from 'node:vm';
import { toChildArray, type VNode } from 'preact';

import brandMark from '../../assets/brand-mark.json';
import { Sound } from '../src/app/sound';
import { InstanceGlyph, InstanceTile, type VisualInstance } from '../src/ui/InstanceVisual';
import { Logo } from '../src/ui/Logo';
import { MicrosoftMark } from '../src/ui/MicrosoftMark';
import * as skinThree from '../src/accounts/three';
import { LOADER_LABELS, type LoaderKey } from '../src/create/defaults';
import { LoaderLogo, loaderLogoSrc } from '../src/create/loader-logos';

type LooseProps = Record<string, any>;

function functionalResult(vnode: VNode): VNode<LooseProps> {
  assert.equal(typeof vnode.type, 'function');
  return (vnode.type as (props: LooseProps) => VNode<LooseProps>)(vnode.props);
}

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

test('Logo projects every path and viewBox directly from the sole brand manifest', () => {
  const logo = Logo({ size: 40 });
  assert.equal(logo.type, 'svg');
  assert.equal(logo.props.viewBox, brandMark.view_box.join(' '));
  assert.equal(logo.props.width, 40);
  assert.equal(logo.props.height, 40);

  const paths = toChildArray(logo.props.children).map((group) => {
    assert.equal(typeof group, 'object');
    return toChildArray((group as VNode).props.children)[0] as VNode;
  });
  assert.deepEqual(
    paths.map((path) => (path.props as LooseProps).d),
    [brandMark.paths.left_gills, brandMark.paths.right_gills, brandMark.paths.face],
  );
  assert.ok(paths.every((path) => (path.props as LooseProps).fill === brandMark.colors.interface));
  assert.equal((paths[2].props as LooseProps).fillRule, 'evenodd');
});

test('all LoaderKey values retain their assets in create and instance glyphs', () => {
  const expected: Record<LoaderKey, string> = {
    vanilla: 'vanilla_icon.svg',
    fabric: 'fabric_icon.svg',
    forge: 'forge_icon.svg',
    neoforge: 'neoforge_icon.svg',
    quilt: 'quilt_icon.svg',
  };
  const loaderKeys = Object.keys(LOADER_LABELS) as LoaderKey[];
  assert.deepEqual(Object.fromEntries(loaderKeys.map((loader) => [loader, loaderLogoSrc(loader)])), expected);
  assert.equal(new Set(Object.values(expected)).size, loaderKeys.length);

  for (const loader of loaderKeys) {
    const createMark = LoaderLogo({ loader, size: 18 });
    assert.equal(createMark.type, 'span');
    assert.equal(createMark.props.style['--cp-loader-src'], `url("${expected[loader]}")`);
    assert.equal(createMark.props.style.width, '18px');

    const instance: VisualInstance = {
      id: `instance-${loader}`,
      name: loader,
      version_id: 'missing-version',
      art_seed: 1,
      version_display: { loader_key: loader },
    };
    const glyph = functionalResult(InstanceGlyph({ inst: instance, className: 'fixture-glyph' }));
    assert.equal(glyph.type, 'span');
    assert.equal((glyph.props as LooseProps).class, 'fixture-glyph fixture-glyph--mask');
    assert.equal((glyph.props as LooseProps).style['--cp-loader-src'], `url("${expected[loader]}")`);
    const tile = InstanceTile({ inst: instance });
    const mark = functionalResult(tile.props.children as VNode);
    assert.equal(mark.props.style['--cp-loader-src'], glyph.props.style['--cp-loader-src']);
  }
});

test('Microsoft authentication renders the local symbol at the requested size', () => {
  const mark = MicrosoftMark({ size: 21, class: 'auth-mark' });
  assert.equal(mark.type, 'img');
  assert.equal(mark.props.src, 'microsoft-auth-symbol.svg');
  assert.equal(mark.props.width, 21);
  assert.equal(mark.props.height, 21);
  assert.equal(mark.props.alt, '');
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
