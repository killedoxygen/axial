import type { JSX } from 'preact';
import { useMemo, useState } from 'preact/hooks';
import { Chip, Input } from './Atoms';
import { Segmented } from './Segmented';
import { buildWindowPresets, type WindowPresetSpec } from './screen-presets';

const MIN_DIM = 320;
const MAX_DIM = 8192;
const GAME_DEFAULT: WindowPresetSpec = { id: 'default', label: 'Default', w: 854, h: 480 };

function clampDim(value: number): number {
  const even = Math.round(value / 2) * 2;
  return Math.max(MIN_DIM, Math.min(MAX_DIM, even));
}

export function WindowField({
  width,
  height,
  inherit,
  onCommit,
}: {
  width: number;
  height: number;
  inherit?: { active: boolean; label: string };
  onCommit: (w: number, h: number) => void;
}): JSX.Element {
  const [wDraft, setWDraft] = useState<string | null>(null);
  const [hDraft, setHDraft] = useState<string | null>(null);

  const presets = useMemo<WindowPresetSpec[]>(() => {
    const fits = buildWindowPresets()
      .filter((preset) => preset.w > 0)
      .reverse();
    return [GAME_DEFAULT, ...fits];
  }, []);

  const inheriting = inherit?.active === true;
  const activePreset = inheriting ? '' : (presets.find((p) => p.w === width && p.h === height)?.id ?? 'custom');

  const commitDrafts = (event: JSX.TargetedFocusEvent<HTMLDivElement>): void => {
    if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
    const w = wDraft ? clampDim(Number(wDraft)) : width;
    const h = hDraft ? clampDim(Number(hDraft)) : height;
    setWDraft(null);
    setHDraft(null);
    if (w !== width || h !== height) onCommit(w, h);
  };

  const onDimKeyDown = (e: KeyboardEvent): void => {
    if (e.key === 'Enter') (e.currentTarget as HTMLInputElement | null)?.blur();
  };

  return (
    <div class="cp-winfield">
      <Segmented<string>
        ariaLabel="Window size preset"
        value={activePreset}
        onChange={(presetId) => {
          const preset = presets.find((item) => item.id === presetId);
          if (!preset) return;
          if (!inheriting && preset.w === width && preset.h === height) return;
          onCommit(preset.w, preset.h);
        }}
        options={[
          ...presets.map((preset) => ({ value: preset.id, label: preset.label, title: `${preset.w} × ${preset.h}` })),
          ...(activePreset === 'custom' ? [{ value: 'custom', label: 'Custom' }] : []),
        ]}
      />
      <div class="cp-winfield-dims" onFocusOut={commitDrafts}>
        <label>
          <span>Width</span>
          <Input type="number" value={wDraft ?? String(width)} onChange={setWDraft} onKeyDown={onDimKeyDown} />
        </label>
        <label>
          <span>Height</span>
          <Input type="number" value={hDraft ?? String(height)} onChange={setHDraft} onKeyDown={onDimKeyDown} />
        </label>
      </div>
      {inherit?.active && <Chip title={inherit.label}>Global</Chip>}
    </div>
  );
}
