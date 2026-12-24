import type { JSX } from 'preact';
import { Icon } from '../ui/Icons';
import type { Launcher } from '../generated/Launcher';

/** The others have a file with their own name. */
const SHARED: Partial<Record<Launcher, string>> = {
  minecraft: 'vanilla_icon.svg',
  elyprism: 'launcher_prism.svg',
  freesm: 'launcher_prism.svg',
};

/** A launcher's own logo in the colour of the text around it. */
export function LauncherMark({ launcher, name }: { launcher: Launcher; name?: string }): JSX.Element {
  if (launcher === 'folder') return <Icon name="folder" size={14} />;
  return (
    <span
      class="cp-launcher"
      style={{ '--src': `url("${SHARED[launcher] ?? `launcher_${launcher}.svg`}")` }}
      role={name ? 'img' : undefined}
      aria-label={name}
      aria-hidden={!name}
      title={name}
    />
  );
}
