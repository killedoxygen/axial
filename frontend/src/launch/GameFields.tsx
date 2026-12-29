import type { ComponentChildren, JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import type { ConfigView } from '../generated/ConfigView';
import type { InstancePatch } from '../generated/InstancePatch';
import { heapGuidance, isAutomaticMemory } from '../settings/memory';
import { config, systemInfo } from '../settings/state';
import { Field, Reset, Switch } from '../ui/Field';
import { MemoryField } from '../ui/MemoryField';
import { SelectField } from '../ui/Select';
import { WindowField } from '../ui/WindowField';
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

/** The mode and the preset together say one thing: whose Java arguments a game gets. */
function argumentsOf(mode: string, preset: string): string {
  if (mode === PLAIN || (mode === 'custom' && !preset)) return PLAIN;
  return preset || TUNED;
}
function argumentsPatch(choice: string): Pick<InstancePatch, 'performance_mode' | 'jvm_preset'> {
  if (choice === TUNED || choice === PLAIN) return { performance_mode: choice, jvm_preset: '' };
  return { performance_mode: 'custom', jvm_preset: choice };
}

function Memory({ game, own, commit }: { game: Game; own: boolean; commit: Commit }): JSX.Element {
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
  version,
  commit,
}: {
  game: Game;
  own: boolean;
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
        own && value !== inherited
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
          { value: PLAIN, label: 'Only Minecraft’s own' },
        ]}
        onChange={(choice) => {
          const same = own && choice === inherited;
          commit(same ? { performance_mode: '', jvm_preset: '' } : argumentsPatch(choice), { label: 'Java arguments' });
        }}
      />
    </Field>
  );
}

/** Only vanilla instances are offered it. */
export function FastStart({ on, onChange }: { on: boolean; onChange: () => void }): JSX.Element {
  return (
    <Switch
      name="Fast start"
      note="Prepares the game ahead. Needs automatic Java and no arguments of your own."
      on={on}
      onChange={onChange}
    />
  );
}

/** What a game starts with: for every game in Settings, or for one instance. */
export function GameFields({
  game,
  own = false,
  version,
  commit,
  java,
  children,
}: {
  game: Game;
  /** One instance, which goes by Settings until it has a value of its own. */
  own?: boolean;
  version?: string;
  commit: Commit;
  /** Which Java, which Settings and an instance keep in different ways. One that is not made yet has none. */
  java?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  const base: Partial<ConfigView> = config.value ?? {};
  return (
    <div class="cp-settings">
      <Memory game={game} own={own} commit={commit} />
      <div class="cp-setting-line">
        <Field
          name="Game window"
          onReset={
            own && (game.window_width > 0 || game.window_height > 0)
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
        <JavaArguments game={game} own={own} version={version} commit={commit} />
        {java}
      </div>
      {children}
    </div>
  );
}
