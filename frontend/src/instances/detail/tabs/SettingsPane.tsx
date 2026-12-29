import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { InstancePatch } from '../../../generated/InstancePatch';
import type { JavaSelection } from '../../../generated/JavaSelection';
import { GameFields } from '../../../launch/GameFields';
import { JavaPathField, JvmArgsInput } from '../../../launch/RuntimeFields';
import { saveInOrder, useAutoSave } from '../../../settings/autosave';
import { config } from '../../../settings/state';
import { Switch } from '../../../ui/Field';
import { updateInstance } from '../../api';
import { updateInstanceInList } from '../../state';

const INHERITED_JAVA: JavaSelection = { kind: 'inherited' };

export function SettingsPane({ inst }: { inst: EnrichedInstance }): JSX.Element {
  return <InstanceSettings key={inst.id} inst={inst} />;
}

function InstanceSettings({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const flushArgs = useRef<() => void>(() => {});
  const { commit } = useAutoSave({
    send: async (patch: InstancePatch) => updateInstanceInList(await saveInOrder(() => updateInstance(inst.id, patch))),
    errorLabel: 'instance settings',
    flushPending: () => flushArgs.current(),
  });

  const javaSelection = inst.java_selection ?? INHERITED_JAVA;
  const savedJava = javaSelection.kind === 'component' ? javaSelection.component : undefined;
  const [javaPath, setJavaPath] = useState('');
  useEffect(() => setJavaPath(''), [javaSelection.kind, savedJava]);

  const savedArgs = inst.extra_jvm_args ?? '';
  const [jvmArgs, setJvmArgs] = useState(savedArgs);
  const argsTimer = useRef<number | null>(null);
  const pendingArgs = useRef<string | null>(null);
  useEffect(() => {
    if (pendingArgs.current === null) setJvmArgs(savedArgs);
  }, [savedArgs]);

  const commitArgs = (next: string): void => {
    pendingArgs.current = null;
    if (next === savedArgs) return;
    commit({ extra_jvm_args: next }, { label: 'Java arguments', revert: () => setJvmArgs(savedArgs) });
  };

  const onArgsChange = (next: string): void => {
    setJvmArgs(next);
    pendingArgs.current = next;
    if (argsTimer.current !== null) window.clearTimeout(argsTimer.current);
    argsTimer.current = window.setTimeout(() => {
      argsTimer.current = null;
      flushArgs.current();
    }, 600);
  };

  flushArgs.current = () => {
    if (argsTimer.current !== null) {
      window.clearTimeout(argsTimer.current);
      argsTimer.current = null;
    }
    if (pendingArgs.current !== null) commitArgs(pendingArgs.current);
  };

  return (
    <div class="cp-pane">
      <GameFields
        own
        game={inst}
        version={inst.minecraft_version}
        commit={commit}
        java={
          <JavaPathField
            value={javaPath}
            selection={javaSelection}
            inherited={config.value?.java_path_override}
            onChange={setJavaPath}
            onCommit={(next) => {
              if ((next === '' && javaSelection.kind === 'inherited') || next === savedJava) return;
              commit({ java_path: next }, { label: 'Java', revert: () => setJavaPath('') });
            }}
          />
        }
      >
        <JvmArgsInput value={jvmArgs} onChange={onArgsChange} />
        {inst.loader_key === 'vanilla' && (
          <Switch
            name="Fast start"
            note="Prepares the game ahead. Needs automatic Java and no arguments of your own."
            on={inst.auto_optimize}
            onChange={() => commit({ auto_optimize: !inst.auto_optimize }, { label: 'fast start' })}
          />
        )}
      </GameFields>
    </div>
  );
}
