import type { JSX } from 'preact';
import { Icon } from '../ui/Icons';

export function OfflineSkinNote(): JSX.Element {
  return (
    <>
      <Icon name="alert" size={20} />
      <span>Offline skins don’t show in Minecraft yet.</span>
    </>
  );
}
