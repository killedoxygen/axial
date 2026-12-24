import type { JSX } from 'preact';
import type { Launcher } from '../generated/Launcher';

const MARKS: Record<Launcher, string> = {
  prism: 'launcher_prism.svg',
  multi_mc: 'launcher_multimc.svg',
  modrinth: 'launcher_modrinth.svg',
  curse_forge: 'launcher_curseforge.svg',
  minecraft: 'vanilla_icon.svg',
};

/** A launcher's own logo in the colour of the text around it. */
export function LauncherMark({ launcher, name }: { launcher: Launcher; name?: string }): JSX.Element {
  return (
    <span
      class="cp-launcher"
      style={{ '--src': `url("${MARKS[launcher]}")` }}
      role={name ? 'img' : undefined}
      aria-label={name}
      aria-hidden={!name}
      title={name}
    />
  );
}
