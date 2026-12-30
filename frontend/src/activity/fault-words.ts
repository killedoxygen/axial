import type { Fault } from '../generated/Fault';
import type { FaultMod } from '../generated/FaultMod';
import type { FaultPlace } from '../generated/FaultPlace';
import type { FaultState } from '../generated/FaultState';
import type { FixStep } from '../generated/FixStep';
import type { MissingNeed } from '../generated/MissingNeed';
import type { ModChange } from '../generated/ModChange';
import type { Sign } from '../generated/Sign';
import { isMacPlatform } from '../platform/native';
import type { FaceTone } from '../ui/Face';

export interface FaultWords {
  tone: FaceTone;
  title: string;
  lines: string[];
}

type State<K extends FaultState['kind']> = Extract<FaultState, { kind: K }>;

const NAMES: Record<string, string> = {
  minecraft: 'Minecraft',
  java: 'Java',
  fabric: 'Fabric API',
  'fabric-api': 'Fabric API',
  fabricloader: 'Fabric Loader',
  quilt_loader: 'Quilt Loader',
  neoforge: 'NeoForge',
  forge: 'Forge',
};
const LOADERS = new Set(['fabricloader', 'quilt_loader', 'neoforge', 'forge']);
const NUMBERS = ['No', 'One', 'Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine'];
const LINES = 4;
const SIGNS: Record<Sign, string> = {
  changed: 'was changed after Axial downloaded it',
  logins: 'knows where your logins are kept',
  session: 'can give your Minecraft login away',
  reports: 'reports to a private address',
  loads: 'loads more code from the internet',
  stays: 'changes what your computer starts or blocks',
  watches: 'checks whether someone examines it',
  hides: 'hides what it connects to',
  scrambled: 'is written so that nobody can read it',
};
const EITHER = 'Each of them works without the other, so disabling one is enough.';

const numberWord = (value: number): string => NUMBERS[value] ?? String(value);

/** What a mod calls something it needs, as a name. */
function nameOf(id: string): string {
  const words = id.split(/[-_]+/).map((word) => word.charAt(0).toUpperCase() + word.slice(1));
  return NAMES[id] ?? words.join(' ');
}

export function listed(names: string[]): string {
  if (names.length < 2) return names[0] ?? '';
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]!}`;
}

const named = (mods: FaultMod[]): string => listed(mods.map((mod) => mod.name));

function where(place: FaultPlace): string {
  switch (place.kind) {
    case 'start':
      return 'before the title screen';
    case 'menu':
      return 'at the title screen';
    case 'world':
      return `in the world ${place.name}`;
    case 'server':
      return 'while you played on a server';
  }
}

function blames(who: string, place: FaultPlace, several: boolean): string {
  return place.kind === 'start'
    ? `${who} ${several ? 'stop' : 'stops'} the game from starting`
    : `${who} ${several ? 'make' : 'makes'} the game close ${where(place)}`;
}

/** "10 to 40 seconds" or "2 to 6 minutes" */
function range([least, most]: [number, number]): string {
  if (most < 90) {
    const [from, to] = [least, most].map((seconds) => Math.max(1, Math.round(seconds / 10)) * 10);
    return from === to ? `about ${to} seconds` : `${from} to ${to} seconds`;
  }
  const from = Math.max(1, Math.round(least / 60));
  const to = Math.max(from, Math.ceil(most / 60));
  if (to === 1) return 'about a minute';
  return from === to ? `about ${to} minutes` : `${from} to ${to} minutes`;
}

function toGo(seconds: number): string {
  if (seconds < 15) return 'A few seconds to go.';
  if (seconds < 90) return `About ${Math.round(seconds / 10) * 10} seconds to go.`;
  return `About ${Math.round(seconds / 60)} minutes to go.`;
}

/** What is different since the game last ran well, or nothing if that is unknown. */
function since(changes: ModChange[]): string[] {
  if (changes.length === 0) return [];
  if (changes.length > 3) return [`Since it last ran well, ${changes.length} mods were added or changed.`];
  const updated = changes.filter((change) => change.before).map((change) => change.name);
  const added = changes.filter((change) => !change.before).map((change) => change.name);
  const parts = [
    updated.length > 0 && `${listed(updated)} ${updated.length === 1 ? 'was' : 'were'} updated`,
    added.length > 0 && `${listed(added)} ${added.length === 1 ? 'was' : 'were'} added`,
  ];
  return [`Since it last ran well, ${parts.filter(Boolean).join(' and ')}.`];
}

const askerOf = (need: MissingNeed): string => need.asker?.name ?? nameOf(need.asker_id);
export const neededOf = (need: MissingNeed): string => need.present?.name ?? nameOf(need.id);
/** It is there, in a version that the mod cannot use. */
export const isMisfit = (need: MissingNeed): boolean => need.present !== null || need.present_version !== null;

function misfitWords(need: MissingNeed): [title: string, line: string] {
  const asker = askerOf(need);
  const needed = neededOf(need);
  const { wanted, present_version: version } = need;
  if (need.id === 'minecraft' || need.id === 'java' || LOADERS.has(need.id)) {
    return [
      wanted ? `${asker} needs ${needed} ${wanted}` : `${asker} needs another version of ${needed}`,
      version ? `This instance has ${needed} ${version}.` : 'This instance has another version.',
    ];
  }
  const has = version ? `, and you have ${version}` : '';
  return [
    wanted?.endsWith('or newer') ? `${needed} is too old for ${asker}` : `${needed} doesn’t fit ${asker}`,
    `${asker} needs ${wanted ? `version ${wanted}` : 'another version'}${has}.`,
  ];
}

function needsWords({ needs }: State<'needs'>): [title: string, lines: string[]] {
  const [first] = needs;
  if (first && needs.length === 1) {
    if (!isMisfit(first))
      return [`${askerOf(first)} needs ${neededOf(first)}`, [`${neededOf(first)} isn’t installed.`]];
    const [title, line] = misfitWords(first);
    return [title, [line]];
  }
  const askers = new Set(needs.map(askerOf));
  const isMissing = needs.every((need) => !isMisfit(need));
  const who = askers.size === 1 ? [...askers][0]! : `${numberWord(askers.size)} mods`;
  const title = !isMissing
    ? 'Some mods don’t fit together'
    : askers.size === 1
      ? `${who} needs ${needs.length} mods that aren’t installed`
      : `${who} need something that isn’t installed`;
  const lines = needs.map((need) =>
    isMisfit(need) ? misfitWords(need)[1] : `${askerOf(need)} needs ${neededOf(need)}.`,
  );
  if (lines.length <= LINES) return [title, lines];
  return [title, [...lines.slice(0, LINES - 1), `And ${lines.length - LINES + 1} more.`]];
}

function namedWords({ place, search }: Fault, { is_certain, reason, mods }: State<'named'>): FaultWords {
  const who = named(mods);
  const several = mods.length > 1;
  const it = several ? 'them' : 'it';
  if (reason === 'clash') return { tone: 'err', title: `${who} clash`, lines: [EITHER] };
  if (!is_certain) {
    const check = search ? ` Axial can start once without ${it} to check.` : '';
    return {
      tone: 'err',

      title: `The crash points to ${who}`,
      lines: [`The game closed while ${several ? 'they were' : 'it was'} working.${check}`],
    };
  }
  const needed = Math.max(...mods.map((mod) => mod.needed_by));
  const also = needed > 0 ? `, and ${needed} other ${needed === 1 ? 'mod needs' : 'mods need'} ${it}` : '';
  const why =
    reason === 'misfit'
      ? several
        ? 'These versions don’t fit your game'
        : 'This version doesn’t fit your game'
      : `The game crashed inside ${several ? 'these mods' : 'this mod'}`;
  return { tone: 'err', title: blames(who, place, several), lines: [`${why}${also}.`] };
}

function fixWords(fix: FixStep[], versionOf: (raw: string) => string): string {
  const updated = fix.filter((step) => !step.is_new);
  const added = fix.filter((step) => step.is_new).map((step) => step.title);
  const parts = [
    updated.length === 1 && added.length === 0 && `version ${versionOf(updated[0]!.version)}`,
    updated.length === 1 && added.length > 0 && `${updated[0]!.title} updated`,
    updated.length === 2 && 'both updated',
    updated.length > 2 && `all ${updated.length} updated`,
    added.length > 0 && `${listed(added)} added`,
  ];
  return parts.filter(Boolean).join(' and ');
}

function foundWords(
  place: FaultPlace,
  { groups, fix, is_checking }: State<'found'>,
  versionOf: (raw: string) => string,
): FaultWords {
  const culprits = groups.flat();
  const isClash = groups.length === 1 && culprits.length > 1;
  const it = culprits.length > 1 ? 'them' : 'it';
  const works = place.kind === 'world' ? 'the world stays open' : 'the game reaches the title screen';
  return {
    tone: 'ok',
    title: isClash ? `${named(culprits)} clash` : blames(named(culprits), place, culprits.length > 1),
    lines: [
      fix.length > 0
        ? `With ${fixWords(fix, versionOf)}, ${works}. Axial tried it.`
        : isClash
          ? EITHER
          : is_checking
            ? `The game breaks because of ${it}. Axial is checking whether the rest works.`
            : `Without ${it}, ${works}. Axial tried it.`,
    ],
  };
}

function searchingWords(mods: number, { left, suspect, seconds, is_paused, step }: State<'searching'>): FaultWords {
  const count = suspect
    ? `It looks like ${suspect.name}.`
    : `${left.length} of ${mods} mods ${left.length === 1 ? 'is' : 'are'} left.`;
  const now = is_paused
    ? 'It goes on after your game or download.'
    : step === 'settings'
      ? 'Now without the old settings.'
      : step === 'update'
        ? 'Now with a newer version.'
        : suspect
          ? `Now ${step === 'alone' ? 'with only what it needs' : 'without it'}. ${toGo(seconds)}`
          : toGo(seconds);
  return {
    tone: 'accent',
    title: 'Looking for the mod',
    lines: [`${count} ${now}`, 'Axial starts a private copy of the game, without sound.'],
  };
}

function unclearWords({ place, mods, search, changes }: Fault): string[] {
  if (place.kind === 'server') {
    return ['It left no clear reason, and Axial can’t repeat what happens on a server.', ...since(changes)];
  }
  if (!search) return ['It left no clear reason.', ...since(changes)];
  if (place.kind === 'world') {
    return [
      'It left no clear reason. Axial can open a copy of this world with different mods.',
      `If the game closes there too, that finds the mod in ${range(search)}. Your own world stays as it is.`,
    ];
  }
  return [
    'It left no clear reason. Axial can find the mod by starting a private copy with different mods.',
    `With ${mods} mods that takes ${range(search)}. Your mods, settings and worlds stay as they are.`,
  ];
}

function fineWords({ place, mods, changes }: Fault, { cause }: State<'fine'>): FaultWords {
  if (cause === 'faster_start') {
    return {
      tone: 'ok',
      title: 'Your mods are fine',
      lines: [
        `All ${mods} start together. The problem was Axial’s own faster start, so it stays off here until the mods change.`,
      ],
    };
  }
  if (cause === 'world_stays') {
    const world = place.kind === 'world' ? place.name : 'your world';
    return {
      tone: 'info',
      title: `The copy of ${world} stayed open`,
      lines: ['Opening the world isn’t enough to make the game close.', ...since(changes)],
    };
  }
  if (place.kind === 'menu') {
    return {
      tone: 'info',
      title: 'The title screen stayed open',
      lines: ['The game only closes after something you do in the menus.', ...since(changes)],
    };
  }
  return {
    tone: 'info',
    title: 'It didn’t happen again',
    lines: [`The same game with all ${mods} mods reached the title screen this time.`],
  };
}

function dangerousWords({ mods, signs, site }: State<'dangerous'>): FaultWords {
  const several = mods.length > 1;
  const who = mods.length > 2 ? `${numberWord(mods.length)} mods` : named(mods);
  const them = several ? 'them' : 'it';
  const shown = signs.slice(0, 2).map((sign) => SIGNS[sign]);
  const from = site ? ` ${several ? 'They come' : 'It comes'} from ${site}.` : '';
  return {
    tone: 'err',
    title: `${who} ${several ? 'look' : 'looks'} dangerous`,
    lines: [
      `${several ? 'One of them' : 'It'} ${shown.join(' and ')}. That is rare for a mod.`,
      `Axial has not started ${them}.${from} If you don’t know who made ${them}, disable ${them}.`,
    ],
  };
}

/** What happened to a game that failed, and what can be said about it, in the player's words. */
export function faultWords(fault: Fault, versionOf: (raw: string) => string): FaultWords {
  const { state, place, mods } = fault;
  const broken = (title: string, lines: string[]): FaultWords => ({ tone: 'err', title, lines });
  switch (state.kind) {
    case 'dangerous':
      return dangerousWords(state);
    case 'reading':
      return broken('The game crashed', ['Axial is reading what it left behind.']);
    case 'needs':
      return broken(...needsWords(state));
    case 'named':
      return namedWords(fault, state);
    case 'out_of_memory':
      return broken('The game ran out of memory', ['It can have more in the settings of this instance.']);
    case 'outside': {
      const { file, is_graphics } = state;
      return broken(is_graphics ? 'The graphics driver crashed' : 'Something outside the game crashed', [
        is_graphics
          ? `The crash is in ${file}, not in a mod. ${isMacPlatform() ? 'It is part of macOS, so a macOS update' : 'The newest driver for your graphics card'} can help.`
          : `The crash is in ${file}, not in a mod. That file belongs to your system or to another program.`,
        ...(fault.search ? ['If it goes on, Axial can check whether a mod sets it off.'] : []),
      ]);
    }
    case 'old_java': {
      const needs = state.mods.length > 1 ? 'need' : 'needs';
      return broken(state.mods.length > 0 ? `${named(state.mods)} ${needs} a newer Java` : 'A mod needs a newer Java', [
        'The Java that this instance uses is too old for it.',
      ]);
    }
    case 'damaged':
      return broken('Some of the game’s files are damaged', [
        'Install puts them back. Your mods, settings and worlds stay as they are.',
      ]);
    case 'unclear':
      return broken(
        place.kind === 'start' ? 'The game didn’t reach the title screen' : `The game closed ${where(place)}`,
        unclearWords(fault),
      );
    case 'searching':
      return searchingWords(mods, state);
    case 'found':
      return foundWords(place, state, versionOf);
    case 'settings':
      return {
        tone: 'ok',
        title: `${state.culprit.name} stops at its own settings`,
        lines: ['The mod works with fresh settings. Your current ones are kept beside them.'],
      };
    case 'fine':
      return fineWords(fault, state);
    case 'not_mods':
      return {
        tone: 'warn',
        title: 'It isn’t a mod',
        lines: [
          state.helps_fresh_settings
            ? 'The game also closes without any mods, but it starts with fresh game settings.'
            : 'The game also closes without any mods and with fresh settings. Java or the graphics driver can be the cause.',
        ],
      };
    case 'stopped':
      return broken('The search had to stop', [
        'Axial could not start its private copy of the game. Your mods, settings and worlds are as they were.',
      ]);
  }
}
