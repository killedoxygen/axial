import type { ComponentChildren, JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import type { ConfigView } from '../generated/ConfigView';
import type { InstancePatch } from '../generated/InstancePatch';
import { heapGuidance, isAutomaticMemory } from '../settings/memory';
import { config, systemInfo } from '../settings/state';
import { Toggle } from '../ui/Atoms';
import { Field, Reset, Switch } from '../ui/Field';
import { MemoryField } from '../ui/MemoryField';
import { SelectField } from '../ui/Select';
import { WindowField } from '../ui/WindowField';
import { fmtMem } from '../ui/format';
import { buildWindowPresets } from '../ui/screen-presets';
import { useJvmPresets } from './jvm-presets';

/** What Settings and an instance have in common. In an instance, 0 and '' mean: as in Settings. */
export type Game = {
  max_memory_mb: number;
  min_memory_mb: number;
  window_width: number;
  window_height: number;
  jvm_preset: string;
  performance_mode: string;
};
export type Commit = (patch: Pick<InstancePatch, keyof Game>, opts: { label: string; revert?: () => void }) => void;

const TUNED = 'managed';
const PLAIN = 'vanilla';
const PLAIN_LABEL = 'Only Minecraft’s own';

/** The mode and the preset together say one thing: whose Java arguments a game gets. */
function argumentsOf(mode: string, preset: string): string {
  if (mode === PLAIN || (mode === 'custom' && !preset)) return PLAIN;
  return preset || TUNED;
}
function argumentsPatch(choice: string): Pick<InstancePatch, 'performance_mode' | 'jvm_preset'> {
  if (choice === TUNED || choice === PLAIN) return { performance_mode: choice, jvm_preset: '' };
  return { performance_mode: 'custom', jvm_preset: choice };
}

function Memory({
  game,
  own,
  resets,
  commit,
}: {
  game: Game;
  own: boolean;
  resets: boolean;
  commit: Commit;
}): JSX.Element {
  const guidance = heapGuidance(systemInfo.value, config.value);
  const saved = (game.max_memory_mb || guidance.initialMb) / 1024;
  const [gb, setGb] = useState(saved);
  const revert = (): void => setGb(saved);
  useEffect(revert, [saved]);
  const save = (next: number): void => {
    const mb = Math.round(next * 1024);
    commit({ max_memory_mb: mb, min_memory_mb: Math.min(game.min_memory_mb, mb) }, { label: 'memory', revert });
  };
  // Moving the handle ends Automatic.
  const automatic = !own && isAutomaticMemory(config.value) && gb === saved;
  return (
    <MemoryField
      value={gb}
      ceiling={guidance.ceiling}
      recommended={guidance.recommended}
      onChange={setGb}
      onCommit={save}
    >
      {!own ? (
        <Switch
          name="Automatic"
          on={automatic}
          onChange={() => (automatic ? save(saved) : commit({ max_memory_mb: 0 }, { label: 'memory' }))}
        />
      ) : (
        resets &&
        game.max_memory_mb > 0 && (
          <Reset
            what="Memory"
            onReset={() => commit({ max_memory_mb: 0, min_memory_mb: 0 }, { label: 'memory', revert })}
          />
        )
      )}
    </MemoryField>
  );
}

function JavaArguments({
  game,
  own,
  resets,
  version,
  commit,
}: {
  game: Game;
  own: boolean;
  resets: boolean;
  version?: string;
  commit: Commit;
}): JSX.Element {
  const base = config.value;
  const mode = game.performance_mode || base?.performance_mode || TUNED;
  const preset = game.jvm_preset || base?.jvm_preset || '';
  const value = argumentsOf(mode, preset);
  const inherited = argumentsOf(base?.performance_mode ?? TUNED, base?.jvm_preset ?? '');
  const presets = useJvmPresets({ version, saved: preset });
  return (
    <Field
      name="Java arguments"
      onReset={
        resets && value !== inherited
          ? () => commit({ performance_mode: '', jvm_preset: '' }, { label: 'Java arguments' })
          : undefined
      }
      note={presets.find((option) => option.id === value && option.refused)?.detail}
    >
      <SelectField
        ariaLabel="Java arguments"
        value={value}
        options={[
          // An instance cannot go without a preset that Settings gives to all of them.
          ...(own && base?.jvm_preset ? [] : [{ value: TUNED, label: 'Tuned by Axial' }]),
          ...presets.map((option) => ({ value: option.id, label: option.label })),
          { value: PLAIN, label: PLAIN_LABEL },
        ]}
        onChange={(choice) => {
          const same = own && choice === inherited;
          commit(same ? { performance_mode: '', jvm_preset: '' } : argumentsPatch(choice), { label: 'Java arguments' });
        }}
      />
    </Field>
  );
}

const FAST_START_NOTE = 'Prepares the game ahead. Needs automatic Java and no arguments of your own.';

/** Only vanilla instances are offered it. */
export function FastStart({
  on,
  line,
  onChange,
}: {
  on: boolean;
  /** One line in a dialog, where what it does is told when it is pointed at. */
  line?: boolean;
  onChange: () => void;
}): JSX.Element {
  if (!line) return <Switch name="Fast start" note={FAST_START_NOTE} on={on} onChange={onChange} />;
  return (
    <Field name="Fast start">
      <span title={FAST_START_NOTE}>
        <Toggle on={on} ariaLabel="Fast start" onChange={onChange} />
      </span>
    </Field>
  );
}

/** What a game starts with, in a few words: its memory, its window, its Java arguments. */
export function useGameSummary(game: Game, version?: string): string[] {
  const base = config.value;
  const width = game.window_width || base?.window_width || 854;
  const height = game.window_height || base?.window_height || 480;
  const preset = game.jvm_preset || base?.jvm_preset || '';
  const value = argumentsOf(game.performance_mode || base?.performance_mode || TUNED, preset);
  const presets = useJvmPresets({ version, saved: preset });
  return [
    fmtMem((game.max_memory_mb || heapGuidance(systemInfo.value, base).initialMb) / 1024),
    buildWindowPresets().find((size) => size.w === width && size.h === height)?.label ?? `${width} × ${height}`,
    value === TUNED ? 'Tuned by Axial' : (presets.find((option) => option.id === value)?.label ?? PLAIN_LABEL),
  ];
}

/** What a game starts with: for every game in Settings, or for one instance. */
export function GameFields({
  game,
  own = false,
  lines = false,
  version,
  commit,
  java,
  children,
}: {
  game: Game;
  /** One instance, which goes by Settings until it has a value of its own. */
  own?: boolean;
  /** One line each, for a dialog, where all of them go back at once. */
  lines?: boolean;
  version?: string;
  commit: Commit;
  /** Which Java, which Settings and an instance keep in different ways. One that is not made yet has none. */
  java?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  const base: Partial<ConfigView> = config.value ?? {};
  const resets = own && !lines;
  return (
    <div class={lines ? 'cp-lines' : 'cp-settings'}>
      <Memory game={game} own={own} resets={resets} commit={commit} />
      <div class="cp-setting-line">
        <Field
          name="Game window"
          onReset={
            resets && (game.window_width > 0 || game.window_height > 0)
              ? () => commit({ window_width: 0, window_height: 0 }, { label: 'window size' })
              : undefined
          }
        >
          <WindowField
            width={game.window_width || base.window_width || 854}
            height={game.window_height || base.window_height || 480}
            onCommit={(w, h) => commit({ window_width: w, window_height: h }, { label: 'window size' })}
          />
        </Field>
        <JavaArguments game={game} own={own} resets={resets} version={version} commit={commit} />
        {java}
      </div>
      {children}
    </div>
  );
}
