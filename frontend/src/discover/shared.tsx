import type { JSX } from 'preact';
import { Fact, type TabItem } from '../ui/Atoms';
import type { IconName } from '../ui/Icons';
import { InstanceFacts } from '../ui/InstanceState';
import { SelectField } from '../ui/Select';
import { formatCount } from '../ui/format';
import { LOADER_LABELS, type LoaderKey } from '../create/defaults';
import type { ContentKind } from '../generated/ContentKind';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { contentTargets } from './state';

export const KIND_ICON: Record<ContentKind, IconName> = {
  mod: 'puzzle',
  modpack: 'stack',
  resource_pack: 'image',
  shader_pack: 'palette',
};

export const KIND_TABS: TabItem<ContentKind>[] = [
  { id: 'mod', label: 'Mods', icon: KIND_ICON.mod },
  { id: 'modpack', label: 'Modpacks', icon: KIND_ICON.modpack },
  { id: 'resource_pack', label: 'Resource packs', icon: KIND_ICON.resource_pack },
  { id: 'shader_pack', label: 'Shaders', icon: KIND_ICON.shader_pack },
];

export const KIND_NOUN: Record<ContentKind, string> = {
  mod: 'mod',
  modpack: 'modpack',
  resource_pack: 'resource pack',
  shader_pack: 'shader pack',
};

export function gameLabel({ version_display }: EnrichedInstance): string {
  return version_display.supports_mods ? version_display.summary_label : `Minecraft ${version_display.minecraft_label}`;
}

/** Why an instance shows no shaders. */
export const NO_SHADERS =
  'Minecraft shows shaders only with a mod that runs them, and Modrinth has none for this game.';

export function usesLoaderFilter(kind: ContentKind): boolean {
  return kind === 'mod' || kind === 'modpack';
}

export function compareMcDesc(a: string, b: string): number {
  const pa = a.split('.').map(Number);
  const pb = b.split('.').map(Number);
  for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
    const diff = (pb[i] ?? 0) - (pa[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

/** A provider slug as words: `game-mechanics` reads "Game mechanics", `neoforge` "NeoForge". */
export function tagLabel(value: string): string {
  if (value in LOADER_LABELS) return LOADER_LABELS[value as LoaderKey];
  const words = value.replace(/[-_]/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** How used a project is. */
export function ContentStats({ downloads, follows }: { downloads: number; follows: number }): JSX.Element {
  return (
    <>
      <Fact icon="download" title={`${downloads.toLocaleString()} downloads`}>
        {formatCount(downloads)}
      </Fact>
      <Fact icon="user" title={`${follows.toLocaleString()} followers`}>
        {formatCount(follows)}
      </Fact>
    </>
  );
}

/** The instances content can be installed into, as a select; nothing when none fit. */
export function InstanceTargetPicker({
  fits = () => true,
  onPick,
}: {
  fits?: (instance: EnrichedInstance) => boolean;
  onPick: (instanceId: string) => void;
}): JSX.Element | null {
  const options = contentTargets.value.filter(fits).map((instance) => ({
    value: instance.id,
    label: instance.name,
    facts: <InstanceFacts inst={instance} />,
  }));
  if (options.length === 0) return null;
  return (
    <span class="cp-discover-into">
      <SelectField value="" onChange={onPick} options={options} placeholder="Install into…" ariaLabel="Install into" />
    </span>
  );
}
