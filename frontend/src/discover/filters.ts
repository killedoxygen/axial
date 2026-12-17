import type { SelectFieldOption } from '../ui/Select';
import type { ContentKind } from '../generated/ContentKind';
import type { ContentSort } from '../content/api';
import type { CreateVersionRow } from '../generated/CreateVersionRow';
import type { VersionEntry } from '../generated/VersionEntry';
import { compareMcDesc } from './shared';

export const SORT_OPTIONS: SelectFieldOption<ContentSort>[] = [
  { value: 'relevance', label: 'Relevance' },
  { value: 'downloads', label: 'Most downloads' },
  { value: 'follows', label: 'Most followed' },
  { value: 'updated', label: 'Recently updated' },
  { value: 'newest', label: 'Newest' },
];

export const LOADER_OPTIONS: SelectFieldOption<string>[] = [
  { value: '', label: 'Any loader' },
  { value: 'fabric', label: 'Fabric' },
  { value: 'forge', label: 'Forge' },
  { value: 'neoforge', label: 'NeoForge' },
  { value: 'quilt', label: 'Quilt' },
];

export const KIND_CATEGORIES: Record<ContentKind, string[]> = {
  mod: [
    'adventure',
    'decoration',
    'economy',
    'equipment',
    'food',
    'game-mechanics',
    'library',
    'magic',
    'management',
    'minigame',
    'mobs',
    'optimization',
    'social',
    'storage',
    'technology',
    'transportation',
    'utility',
    'worldgen',
  ],
  modpack: [
    'adventure',
    'challenging',
    'combat',
    'kitchen-sink',
    'lightweight',
    'magic',
    'multiplayer',
    'optimization',
    'quests',
    'technology',
  ],
  resource_pack: [
    'combat',
    'decoration',
    'modded',
    'realistic',
    'simplistic',
    'themed',
    'tweaks',
    'utility',
    'vanilla-like',
  ],
  shader_pack: [
    'atmosphere',
    'bloom',
    'colored-lighting',
    'foliage',
    'pbr',
    'reflections',
    'shadows',
    'potato',
    'low',
    'medium',
    'high',
  ],
};

export function gameVersionOptions(known: VersionEntry[], catalog: CreateVersionRow[]): SelectFieldOption<string>[] {
  const ids = new Set(catalog.filter((row) => row.channel === 'stable').map((row) => row.minecraft_version_id));
  for (const version of known) {
    if (!version.loader && /^\d+\.\d+(\.\d+)?$/.test(version.id)) ids.add(version.id);
  }
  return [
    { value: '', label: 'Any version' },
    ...[...ids].sort(compareMcDesc).map((value) => ({ value, label: value })),
  ];
}
