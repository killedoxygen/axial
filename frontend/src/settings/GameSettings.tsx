import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import type { ConfigPatch } from '../generated/ConfigPatch';
import { GameFields } from '../launch/GameFields';
import { JavaPathField } from '../launch/RuntimeFields';
import { saveConfigPatch, useAutoSave } from './autosave';
import { config } from './state';

/** What every game starts with, unless its instance says otherwise. */
export function GameSettings(): JSX.Element {
  const cfg = config.value;
  const { commit } = useAutoSave({ send: saveConfigPatch, errorLabel: 'settings' });
  const savedPath = cfg?.java_path_override ?? '';
  const [path, setPath] = useState(savedPath);
  const revert = (): void => setPath(savedPath);
  useEffect(revert, [savedPath]);
  return (
    <GameFields
      game={{
        max_memory_mb: cfg?.max_memory_mb ?? 0,
        min_memory_mb: cfg?.min_memory_mb ?? 512,
        window_width: cfg?.window_width ?? 0,
        window_height: cfg?.window_height ?? 0,
        jvm_preset: cfg?.jvm_preset ?? '',
        performance_mode: cfg?.performance_mode ?? '',
      }}
      commit={(patch, opts) => commit(patch as ConfigPatch, opts)}
      java={
        <JavaPathField
          value={path}
          onChange={setPath}
          onCommit={(next) => {
            if (next !== savedPath) commit({ java_path_override: next }, { label: 'Java', revert });
          }}
        />
      }
    />
  );
}
