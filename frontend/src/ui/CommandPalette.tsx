import type { SessionSnapshot } from '../generated/SessionSnapshot';
import type { JSX } from 'preact';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { useLeave } from './use-leave';
import { useDraggableOverlay } from './use-draggable-overlay';
import { useScrollEdges } from './scroll-edges';
import { Music } from '../music/music';
import { reloadApplication } from '../settings/autosave';
import { comboParts, effectiveCombos, shortcutById, shortcutMatches, type ShortcutId } from '../app/shortcuts';
import { Sound } from '../app/sound';
import { local, saveLocalState } from '../app/local-state';
import { instances } from '../instances/state';
import { launchSessions } from '../launch/state';
import { instanceActionOf } from '../instances/action';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { commandPaletteOpen, navigate, openAccountSwitcher, openCreate, quickCreate } from '../app/route';
import type { InterfaceRoute } from '../app/local-state';
import { LOADER_LABELS, type LoaderKey } from '../create/defaults';
import { useVersionSearch } from '../create/find';
import { loaderKeyFromSourceId, type VersionRowModel } from '../create/versions';
import { LoaderLogo } from '../create/loader-logos';
import { Button, Kbd, KeyLegend, Keys } from './Atoms';
import { Face } from './Face';
import { Icon, type IconName } from './Icons';
import { InstanceFacts, SessionChip } from './InstanceFacts';
import { InstanceTile } from './InstanceVisual';

type Group = 'instance' | 'create' | 'jump' | 'action';

const GROUPS: ReadonlyArray<{ id: Group; label: string; verb: string }> = [
  { id: 'instance', label: 'Instances', verb: 'Open' },
  { id: 'create', label: 'New instance', verb: 'Create' },
  { id: 'jump', label: 'Jump to', verb: 'Open' },
  { id: 'action', label: 'Actions', verb: 'Run' },
];

const INSTANCE_LIMIT = 12;
const CREATE_LIMIT = 3;
const LEGEND = [
  [['↑', '↓'], 'move'],
  [['↵'], 'select'],
] as const;

interface Command {
  id: string;
  group: Group;
  label: string;
  /** Matched with the label, never shown. */
  keywords?: string;
  icon?: IconName;
  loader?: LoaderKey;
  /** Found by its own search, so not matched against the text again. */
  found?: boolean;
  instance?: EnrichedInstance;
  session?: SessionSnapshot;
  keys?: string[];
  perform: () => void | Promise<void>;
  /** Starts the instance instead of opening it, when that is possible now. */
  play?: () => void;
}

function shortcutKeys(id: ShortcutId): string[] {
  return comboParts(effectiveCombos(shortcutById(id))[0]!);
}

/** Playing keeps its own shortcut here, for the row in hand. */
const playKeys = (): string[] => shortcutKeys('launch-selected').map((key) => (key === 'Enter' ? '↵' : key));

function close(): void {
  commandPaletteOpen.value = false;
}

function buildCommands(): Command[] {
  const go = (route: InterfaceRoute) => (): void => {
    navigate(route);
    close();
  };
  const sessions = launchSessions.value;

  return [
    ...instances.value.map((instance): Command => {
      const session = sessions[instance.id];
      const { loader_label, minecraft_label } = instance.version_display;
      const action = instanceActionOf(instance);
      return {
        id: `instance:${instance.id}`,
        group: 'instance',
        label: instance.name,
        keywords: `${loader_label} ${minecraft_label}`,
        instance,
        session,
        perform: go({ name: 'instance', id: instance.id }),
        play:
          action.kind === 'play' && !action.disabled
            ? () => {
                action.run();
                close();
              }
            : undefined,
      };
    }),
    { id: 'jump:home', group: 'jump', icon: 'home', label: 'Home', perform: go({ name: 'home' }) },
    { id: 'jump:instances', group: 'jump', icon: 'stack', label: 'Instances', perform: go({ name: 'instances' }) },
    {
      id: 'jump:discover',
      group: 'jump',
      icon: 'compass',
      label: 'Discover mods and packs',
      perform: go({ name: 'discover' }),
    },
    {
      id: 'jump:create',
      group: 'jump',
      icon: 'plus',
      label: 'New instance',
      keys: shortcutKeys('new-instance'),
      perform: () => {
        openCreate();
        close();
      },
    },
    {
      id: 'jump:import',
      group: 'jump',
      icon: 'copy',
      label: 'Bring instances over',
      keywords:
        'import migrate move launcher prism multimc modrinth curseforge atlauncher gdlauncher ftb technic tlauncher hmcl',
      perform: go({ name: 'import' }),
    },
    { id: 'jump:downloads', group: 'jump', icon: 'download', label: 'Downloads', perform: go({ name: 'downloads' }) },
    {
      id: 'jump:accounts',
      group: 'jump',
      icon: 'user',
      label: 'Accounts and skins',
      perform: go({ name: 'accounts' }),
    },
    {
      id: 'jump:settings',
      group: 'jump',
      icon: 'settings',
      label: 'Settings',
      keys: shortcutKeys('open-settings'),
      perform: go({ name: 'settings' }),
    },
    {
      id: 'action:music',
      group: 'action',
      icon: Music.enabled ? 'music-off' : 'music',
      label: Music.enabled ? 'Mute background music' : 'Play background music',
      perform: () => {
        Music.toggle();
        close();
      },
    },
    {
      id: 'action:sounds',
      group: 'action',
      icon: 'headphones',
      label: local.sounds ? 'Turn UI sounds off' : 'Turn UI sounds on',
      perform: () => {
        local.sounds = !local.sounds;
        Sound.enabled = local.sounds;
        saveLocalState();
        if (local.sounds) Sound.ui('affirm');
        close();
      },
    },
    {
      id: 'action:account',
      group: 'action',
      icon: 'refresh',
      label: 'Switch account',
      perform: () => {
        openAccountSwitcher();
        close();
      },
    },
    {
      id: 'action:reload',
      group: 'action',
      icon: 'refresh',
      label: 'Reload launcher',
      keys: ['F5'],
      perform: () => void reloadApplication(),
    },
  ];
}

/** A version the typed text names, such as `f1131`, offered as the instance it would make. */
function createCommand(version: VersionRowModel): Command {
  const loader = loaderKeyFromSourceId(version.sourceId);
  return {
    id: `create:${version.selectionId}`,
    group: 'create',
    label: `${LOADER_LABELS[loader]} ${version.displayName}`,
    loader,
    found: true,
    perform: () => {
      quickCreate(version);
      close();
    },
  };
}

function score(command: Command, query: string): number {
  if (!query || command.found) return 1;
  const hay = `${command.label} ${command.keywords ?? ''}`.toLowerCase();
  if (hay.startsWith(query)) return 4;
  if (hay.includes(` ${query}`)) return 3;
  if (hay.includes(query)) return 2;
  let from = 0;
  for (const ch of query) {
    from = hay.indexOf(ch, from);
    if (from === -1) return 0;
    from += 1;
  }
  return 1;
}

/** The matches as they are shown: by group, best first within each, so the arrow keys follow the page. */
function matchSections(commands: Command[], query: string): Array<{ label: string; verb: string; items: Command[] }> {
  const needle = query.trim().toLowerCase();
  const scored = commands
    .map((command) => ({ command, score: score(command, needle) }))
    .filter((match) => match.score > 0)
    .sort((a, b) => b.score - a.score);
  return GROUPS.map(({ id, label, verb }) => ({
    label,
    verb,
    items: scored
      .filter((match) => match.command.group === id)
      .slice(0, id === 'instance' ? INSTANCE_LIMIT : undefined)
      .map((match) => match.command),
  })).filter((section) => section.items.length > 0);
}

function CommandRow({
  command,
  verb,
  active,
  onHold,
}: {
  command: Command;
  verb: string;
  active: boolean;
  onHold: () => void;
}): JSX.Element {
  const { instance } = command;
  return (
    <div
      id={`cp-cmd-${command.id}`}
      class="cp-cmd-item"
      role="option"
      tabIndex={-1}
      aria-selected={active}
      data-active={active}
      data-sound-silent="true"
      onMouseMove={onHold}
      onClick={() => void command.perform()}
    >
      <span class="cp-cmd-lead">
        {instance ? (
          <InstanceTile inst={instance} />
        ) : command.loader ? (
          <LoaderLogo loader={command.loader} size={16} class="cp-cmd-loader" />
        ) : (
          command.icon && <Icon name={command.icon} size={16} stroke={1.8} />
        )}
      </span>
      <span class="cp-cmd-name">{command.label}</span>
      {instance && (
        <span class="cp-chips">
          {command.session && <SessionChip session={command.session} />}
          <InstanceFacts inst={instance} />
        </span>
      )}
      <span class="cp-cmd-end">
        {command.keys && <Keys parts={command.keys} />}
        {command.play && (
          <Button
            size="sm"
            variant="secondary"
            icon="play"
            sound="launchPress"
            onClick={(event) => {
              event.stopPropagation();
              command.play!();
            }}
          >
            Play
          </Button>
        )}
        {(active || instance) && (
          <span class="cp-cmd-verb">
            {verb}
            <Kbd>↵</Kbd>
          </span>
        )}
      </span>
    </div>
  );
}

export function CommandPalette(): JSX.Element | null {
  const open = commandPaletteOpen.value;
  const [query, setQuery] = useState('');
  const [activeId, setActiveId] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const leaving = useLeave<HTMLDivElement>();
  const drag = useDraggableOverlay<HTMLDivElement>({ id: 'command-center', enabled: open });

  // Text with a version in it may name an instance to create; anything else is left to the commands.
  const versions = useVersionSearch(open && /\d/.test(query) ? query : '', { source: 'vanilla', limit: CREATE_LIMIT });
  const creatable = (versions?.rows ?? []).filter((version) => version.createEnabled);
  const commands = open ? [...buildCommands(), ...creatable.map(createCommand)] : [];
  const sections = useMemo(() => {
    const matched = matchSections(commands, query);
    // Text that names a loader is asking for that instance, ahead of whatever else it happens to resemble.
    const create = versions?.loader ? matched.findIndex((section) => section.items[0]?.group === 'create') : -1;
    return create > 0 ? [matched[create]!, ...matched.filter((_, index) => index !== create)] : matched;
  }, [commands, query, versions?.loader]);
  const flat = sections.flatMap((section) => section.items);
  const active = flat.find((command) => command.id === activeId) ?? flat[0] ?? null;

  // Opening starts clean and hands focus back to where it was on close.
  useEffect(() => {
    if (!open) return undefined;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setQuery('');
    setActiveId(null);
    const frame = window.requestAnimationFrame(() => inputRef.current?.focus());
    return () => {
      window.cancelAnimationFrame(frame);
      if (opener?.isConnected && (!document.activeElement || document.activeElement === document.body)) opener.focus();
    };
  }, [open]);

  // Enter must never meet the rows of the text before.
  useLayoutEffect(() => {
    if (!open) return undefined;
    const onKey = (event: KeyboardEvent): void => {
      const step = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0;
      if (step !== 0) {
        const at = active ? flat.indexOf(active) : -1;
        const next = flat[Math.max(0, Math.min(flat.length - 1, at + step))];
        if (next) setActiveId(next.id);
      } else if (active?.play && shortcutMatches(shortcutById('launch-selected'), event)) {
        active.play();
      } else if (event.key === 'Enter') {
        if (active) void active.perform();
      } else if (event.key === 'Escape') {
        close();
      } else if (event.key === 'Tab') {
        inputRef.current?.focus();
      } else {
        return;
      }
      event.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, active, flat]);

  useScrollEdges(listRef, [flat]);
  useLayoutEffect(() => {
    if (active) document.getElementById(`cp-cmd-${active.id}`)?.scrollIntoView({ block: 'nearest' });
  }, [active?.id, flat.length]);

  if (!open) return null;

  return (
    <div
      ref={leaving}
      class="cp-cmd-overlay"
      data-window-drag-strip
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div
        class="cp-cmd cp-pop"
        ref={drag.surfaceRef}
        style={drag.style}
        data-positioned={drag.isPositioned}
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
      >
        <div class="cp-cmd-search" {...drag.dragHandleProps}>
          <Icon name="search" size={16} />
          <input
            ref={inputRef}
            role="combobox"
            aria-expanded="true"
            aria-controls="cp-cmd-list"
            aria-activedescendant={active ? `cp-cmd-${active.id}` : undefined}
            aria-label="Search or jump to"
            placeholder="Search or jump to"
            autocomplete="off"
            spellcheck={false}
            value={query}
            onInput={(event) => {
              setQuery(event.currentTarget.value);
              setActiveId(null);
            }}
          />
          <Kbd>esc</Kbd>
        </div>
        {flat.length === 0 ? (
          <p class="cp-cmd-none" role="status">
            <Face size={24} tone="mute" />
            No matches
          </p>
        ) : (
          <>
            <div class="cp-cmd-list cp-fades" id="cp-cmd-list" ref={listRef} role="listbox" aria-label="Results">
              {sections.map((section) => (
                <div key={section.label} role="group" aria-label={section.label}>
                  <div class="cp-cmd-group">{section.label}</div>
                  {section.items.map((command) => (
                    <CommandRow
                      key={command.id}
                      command={command}
                      verb={section.verb}
                      active={command === active}
                      onHold={() => setActiveId(command.id)}
                    />
                  ))}
                </div>
              ))}
            </div>
            <KeyLegend keys={active?.play ? [...LEGEND, [playKeys(), 'play']] : LEGEND} />
          </>
        )}
      </div>
    </div>
  );
}
