import assert from 'node:assert/strict';
import test from 'node:test';
import { faultWords } from '../src/activity/fault-words';
import type { Fault } from '../src/generated/Fault';
import type { FaultState } from '../src/generated/FaultState';
import type { MissingNeed } from '../src/generated/MissingNeed';

const say = (state: FaultState, more: Partial<Fault> = {}): [string, ...string[]] => {
  const fault: Fault = {
    instance_id: 'a' as Fault['instance_id'],
    place: { kind: 'start' },
    mods: 268,
    state,
    evidence: [],
    changes: [],
    search: [130, 340],
    ...more,
  };
  const { title, lines } = faultWords(fault, (raw) => raw);
  return [title, ...lines];
};
const mod = (name: string, needed_by = 0) => ({ file: `${name}.jar`, name, needed_by });
const need = (more: Partial<MissingNeed>): MissingNeed => ({
  asker: mod('Create'),
  asker_id: 'create',
  id: 'flywheel',
  present: null,
  present_version: null,
  wanted: null,
  ...more,
});

test('a need says whether something is missing, too old or made for another game', () => {
  assert.deepEqual(say({ kind: 'needs', needs: [need({})] }), ['Create needs Flywheel', 'Flywheel isn’t installed.']);
  assert.deepEqual(
    say({
      kind: 'needs',
      needs: [need({ present: mod('Flywheel'), present_version: '0.6', wanted: '1.0 or newer' })],
    }),
    ['Flywheel is too old for Create', 'Create needs version 1.0 or newer, and you have 0.6.'],
  );
  assert.deepEqual(
    say({ kind: 'needs', needs: [need({ id: 'minecraft', present_version: '1.21.1', wanted: '1.20.1' })] }),
    ['Create needs Minecraft 1.20.1', 'This instance has Minecraft 1.21.1.'],
  );
  assert.deepEqual(
    say({ kind: 'needs', needs: [need({}), need({ asker: null, asker_id: 'just_enough_items', id: 'mezz_config' })] }),
    ['Two mods need something that isn’t installed', 'Create needs Flywheel.', 'Just Enough Items needs Mezz Config.'],
  );
});

test('a crash outside the start is never told as one, and a search is only offered where it can repeat it', () => {
  assert.equal(say({ kind: 'unclear' })[0], 'The game didn’t reach the title screen');
  assert.equal(
    say({ kind: 'unclear' }, { place: { kind: 'world', name: 'Meadow' } })[0],
    'The game closed in the world Meadow',
  );
  const server = say({ kind: 'unclear' }, { place: { kind: 'server' }, search: null }).join(' ');
  assert.match(server, /can’t repeat/);
  assert.equal(
    say(
      { kind: 'named', is_certain: true, reason: 'other', mods: [mod('Farm Tick', 1)] },
      { place: { kind: 'world', name: 'Meadow' } },
    ).join(' '),
    'Farm Tick makes the game close in the world Meadow The game crashed inside this mod, and 1 other mod needs it.',
  );
});

test('what a search found is told with what was tried', () => {
  const groups = [[mod('Moonlight Lib')], [mod('Wetland Whimsy')]];
  const found = (groups: ReturnType<typeof mod>[][], fix: ReturnType<typeof step>[], is_checking = false) =>
    say({ kind: 'found', groups, fix, is_checking });
  const step = (title: string, is_new: boolean) => ({
    canonical_id: 'modrinth:x' as never,
    version_id: 'v',
    version: '2.0',
    title,
    is_new,
  });
  assert.equal(
    found(groups, [step('A', false), step('B', false), step('Biolith', true)])[1],
    'With both updated and Biolith added, the game reaches the title screen. Axial tried it.',
  );
  assert.equal(
    found([groups[0]!], [step('A', false)])[1],
    'With version 2.0, the game reaches the title screen. Axial tried it.',
  );
  assert.deepEqual(found([groups.flat()], []), [
    'Moonlight Lib and Wetland Whimsy clash',
    'Each of them works without the other, so disabling one is enough.',
  ]);
  assert.equal(
    found([groups[0]!], [], true)[1],
    'Without it, the game reaches the title screen. Axial is checking the rest.',
  );
});

test('a mod that looks dangerous is told by what it can do', () => {
  const [title, first, second] = say({
    kind: 'dangerous',
    mods: [mod('Free Capes')],
    signs: ['logins', 'reports', 'hides'],
    site: 'cdn.discordapp.com',
  });
  assert.equal(title, 'Free Capes looks dangerous');
  assert.match(first!, /^It knows where your logins are kept and reports to a private address\./);
  assert.match(second!, /It comes from cdn\.discordapp\.com\./);
});
