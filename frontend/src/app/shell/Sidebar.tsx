import type { JSX } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { InstanceTile } from '../../ui/InstanceVisual';
import { Keys, Ring } from '../../ui/Atoms';
import { Icon, type IconName } from '../../ui/Icons';
import { Logo } from '../../ui/Logo';
import { PlayerHeadPreview } from '../../ui/PlayerHeadPreview';
import { Popover } from '../../ui/Popover';
import { hideTip, tipProps } from '../../ui/Tip';
import { route, navigate, openCreate, openAccountSwitcher } from '../route';
import type { InterfaceRoute } from '../local-state';
import { launchSessions } from '../../launch/state';
import { instances } from '../../instances/state';
import { installProgress } from '../../install/queue';
import { instanceInstallStatus } from '../../install/status';
import { activeAccount } from '../../accounts/snapshot';
import { accountSkinSrc } from '../../accounts/player-skin';
import { AccountHead, AccountKindChip } from '../../accounts/account-face';
import { Music, musicStateVersion } from '../../music/music';
import { local } from '../local-state';
import { setButtonSounds } from '../sound';
import { openInstanceContextMenu } from '../../instances/detail/instance-menu';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import { shortcutKeys } from '../shortcuts';
import { launchSessionActivityLabel, launchSessionIsPlaying } from '../../launch/presenters';
import { settleChildren } from '../../ui/motion';
import { useScrollEdges } from '../../ui/scroll-edges';

function isRouteActive(target: InterfaceRoute, current: InterfaceRoute): boolean {
  if (target.name !== current.name) return false;
  if ('id' in target || 'id' in current) return 'id' in target && 'id' in current && target.id === current.id;
  return true;
}

function recentTime(inst: EnrichedInstance): number {
  const lastPlayed = inst.last_played_at ? Date.parse(inst.last_played_at) : 0;
  const created = Date.parse(inst.created_at);
  return Math.max(Number.isFinite(lastPlayed) ? lastPlayed : 0, Number.isFinite(created) ? created : 0);
}

function RailIcon({ name, size = 20 }: { name: IconName; size?: number }): JSX.Element {
  if (name === 'stack') {
    return (
      <span class="cp-rail-icon" aria-hidden="true">
        <svg
          class="cp-rail-icon-svg cp-rail-stack"
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="currentColor"
          focusable="false"
        >
          <path
            class="cp-rail-stack-layer cp-rail-stack-layer--top"
            d="M4.948 4.683A2 2 0 0 1 6.454 4h11.092a2 2 0 0 1 1.505.683l3.5 4C23.683 9.976 22.764 12 21.046 12H2.954C1.235 12 .317 9.976 1.448 8.683l3.5-4ZM17.546 6H6.454l-3.5 4h18.092l-3.5-4Z"
          />
          <path
            class="cp-rail-stack-layer cp-rail-stack-layer--mid"
            d="M2 15a1 1 0 0 1 1-1h18a1 1 0 1 1 0 2H3a1 1 0 0 1-1-1Z"
          />
          <path
            class="cp-rail-stack-layer cp-rail-stack-layer--base"
            d="M3 19a1 1 0 0 1 1-1h16a1 1 0 1 1 0 2H4a1 1 0 0 1-1-1Z"
          />
        </svg>
      </span>
    );
  }

  return (
    <span class="cp-rail-icon" aria-hidden="true">
      <Icon name={name} size={size} stroke={1.7} />
    </span>
  );
}

function RailButton({
  icon,
  label,
  target,
  accent,
}: {
  icon: IconName;
  label: string;
  target: InterfaceRoute;
  accent?: boolean;
}): JSX.Element {
  const current = route.value;
  const active =
    isRouteActive(target, current) ||
    (target.name === 'instances' && (current.name === 'instance' || current.name === 'import')) ||
    (target.name === 'discover' && current.name === 'content');
  return (
    <button
      class="cp-rail-btn"
      data-sound="tile"
      data-active={active}
      data-accent={accent}
      data-icon={icon}
      onClick={() => {
        hideTip();
        navigate(target);
      }}
      aria-label={label}
      {...tipProps(label, 'right')}
    >
      <RailIcon name={icon} />
    </button>
  );
}

function InstallRing({ active }: { active: boolean }): JSX.Element {
  return <Ring size={44} edge={12} progress={(active && installProgress.value?.pct) || null} />;
}

function RailTray(): JSX.Element {
  const current = route.value;
  const list = [...instances.value].sort((a, b) => recentTime(b) - recentTime(a) || a.name.localeCompare(b.name));
  const listRef = useRef<HTMLDivElement | null>(null);
  useScrollEdges(listRef, [list.length]);
  return (
    <div class="cp-rail-tray">
      {list.length > 0 && (
        <div
          class="cp-rail-instances cp-fades"
          data-settles
          ref={(element) => {
            listRef.current = element;
            return settleChildren(element);
          }}
        >
          {list.map((inst) => {
            const active = current.name === 'instance' && current.id === inst.id;
            const session = launchSessions.value[inst.id];
            const playing = launchSessionIsPlaying(session);
            const sessionLabel = launchSessionActivityLabel(session);
            const install = instanceInstallStatus(inst);
            const installing = install.installing;
            const installLabel = install.state === 'queued' ? 'Queued' : 'Installing';
            const label = installing
              ? `${inst.name}: ${installLabel}`
              : session
                ? `${inst.name}: ${sessionLabel}`
                : inst.name;
            return (
              <button
                key={inst.id}
                class="cp-rail-tile"
                data-sound="tile"
                data-active={active}
                data-running={playing}
                data-session-active={Boolean(session)}
                data-installing={installing}
                onClick={() => {
                  hideTip();
                  navigate({ name: 'instance', id: inst.id });
                }}
                onContextMenu={(e) => {
                  hideTip();
                  openInstanceContextMenu(e, inst);
                }}
                aria-label={label}
                {...tipProps(label, 'right')}
              >
                <InstanceTile inst={inst} className="cp-rail-tile-art" />
                {installing && <InstallRing active={install.state === 'active'} />}
              </button>
            );
          })}
        </div>
      )}
      <button
        class="cp-rail-btn"
        data-accent="true"
        data-icon="plus"
        onClick={() => {
          hideTip();
          openCreate();
        }}
        aria-label="New instance"
        {...tipProps('New instance', 'right')}
      >
        <RailIcon name="plus" />
      </button>
    </div>
  );
}

function UserMenu({ onClose }: { onClose: () => void }): JSX.Element {
  musicStateVersion.value;
  const musicOn = Music.enabled;
  const soundsOn = local.sounds;

  const account = activeAccount();

  const toggleSounds = (): void => setButtonSounds(!soundsOn);

  const toggleMusic = (): void => {
    Music.toggle();
  };

  const MenuRow = ({
    icon,
    label,
    onSelect,
    right,
    checked,
  }: {
    icon: IconName;
    label: string;
    onSelect: () => void;
    right?: JSX.Element;
    /**
     * A setting that the row switches: looks like a switch and is announced as a checked
     * menu item.
     */
    checked?: boolean;
  }): JSX.Element => (
    <button
      class="cp-menu-item"
      data-sound={checked === undefined ? 'choose' : checked ? 'off' : 'on'}
      role={checked === undefined ? 'menuitem' : 'menuitemcheckbox'}
      aria-checked={checked}
      onClick={onSelect}
    >
      <Icon name={icon} size={14} stroke={1.8} />
      <span>{label}</span>
      {right}
      {checked !== undefined && <span class="cp-toggle" data-on={checked} aria-hidden="true" />}
    </button>
  );

  return (
    <>
      {account && (
        <div class="cp-userm-me">
          <AccountHead account={account} />
          <strong>{account.display_name}</strong>
          <AccountKindChip account={account} />
        </div>
      )}
      <MenuRow
        icon="refresh"
        label="Switch account"
        right={<Icon name="chevron-right" size={14} />}
        onSelect={() => {
          openAccountSwitcher();
          onClose();
        }}
      />
      <MenuRow
        icon="user"
        label="Accounts and skins"
        onSelect={() => {
          navigate({ name: 'accounts' });
          onClose();
        }}
      />
      <div class="cp-menu-gap" />
      <MenuRow
        icon={soundsOn ? 'volume' : 'volume-off'}
        label="Button sounds"
        onSelect={toggleSounds}
        checked={soundsOn}
      />
      <MenuRow icon={musicOn ? 'music' : 'music-off'} label="Music" onSelect={toggleMusic} checked={musicOn} />
      <div class="cp-menu-gap" />
      <MenuRow
        icon="settings"
        label="Settings"
        onSelect={() => {
          navigate({ name: 'settings' });
          onClose();
        }}
        right={<Keys parts={shortcutKeys('open-settings')} />}
      />
    </>
  );
}

function UserTrigger(): JSX.Element {
  const [open, setOpen] = useState(false);
  const username = activeAccount()?.display_name ?? 'No account';
  const triggerRef = useRef<HTMLButtonElement>(null);
  const close = (): void => setOpen(false);

  return (
    <>
      {open && (
        <Popover
          anchor={triggerRef}
          side="right"
          align="end"
          gap={10}
          onDismiss={close}
          class="cp-userm cp-pop cp-menu"
          role="menu"
        >
          <UserMenu onClose={close} />
        </Popover>
      )}
      <button
        ref={triggerRef}
        class="cp-rail-user"
        type="button"
        data-open={open}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => {
          hideTip();
          setOpen((o) => !o);
        }}
        onPointerEnter={() => {
          void import('../../accounts/AccountSwitcher');
        }}
        aria-label={`${username}, account menu`}
        {...tipProps(username, 'right')}
      >
        <PlayerHeadPreview textureSrc={accountSkinSrc.value ?? undefined} size={34} radius={10} />
      </button>
    </>
  );
}

export function Sidebar(): JSX.Element {
  return (
    <aside class="cp-rail" data-window-drag-strip>
      <div class="cp-rail-brand" aria-hidden="true">
        <Logo className="cp-logo" size={34} />
      </div>
      <RailButton icon="home" label="Home" target={{ name: 'home' }} />
      <RailButton icon="stack" label="Instances" target={{ name: 'instances' }} />
      <RailButton icon="compass" label="Discover" target={{ name: 'discover' }} />
      <div class="cp-rail-slot">
        <RailTray />
      </div>
      <RailButton icon="settings" label="Settings" target={{ name: 'settings' }} />
      <UserTrigger />
    </aside>
  );
}
