import type { JSX } from 'preact';
import { SessionChip } from '../ui/InstanceFacts';
import { useCallback, useState } from 'preact/hooks';
import { InstanceTile } from '../ui/InstanceVisual';
import { Button, Empty, Input } from '../ui/Atoms';
import { Segmented } from '../ui/Segmented';
import { InstanceCard, NewInstanceCard, openOnKey } from '../ui/InstanceCard';
import { openContextMenu } from '../ui/ContextMenu';
import { RowLead, RowMenu } from '../ui/Rows';
import { SelectionActionTray } from '../ui/SelectionActionTray';
import { selectionMenuItem, useSelection } from '../ui/selection';
import { instances } from './state';
import { launchSessions } from '../launch/state';
import { pendingInstall } from './action';
import { InstanceAction } from './InstanceAction';
import { local, saveLocalState } from '../app/local-state';
import { navigate, openCreate } from '../app/route';
import { instanceMenuItems } from './detail/instance-menu';
import { deleteInstancesFlow } from './detail/instance-actions';
import { fmtRelative } from '../ui/format';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { PendingRemovalsNotice } from './PendingRemovalsNotice';
import { settleChildren } from '../ui/motion';

function ListRow({
  inst,
  selected,
  onToggleSelect,
  onContextMenu,
}: {
  inst: EnrichedInstance;
  selected: boolean;
  onToggleSelect: (e: MouseEvent) => void;
  onContextMenu: (e: MouseEvent) => void;
}): JSX.Element {
  const session = launchSessions.value[inst.id];
  const pending = pendingInstall(inst);
  const open = (): void => navigate({ name: 'instance', id: inst.id });
  return (
    <div
      class="cp-tr"
      role="button"
      tabIndex={0}
      aria-label={pending ? `Open ${inst.name}. ${pending}` : `Open ${inst.name}`}
      data-selected={selected}
      onClick={open}
      onKeyDown={(e) => openOnKey(e, open)}
      onContextMenu={onContextMenu}
    >
      <span class="cp-library-name">
        <RowLead name={inst.name} selected={selected} onToggle={onToggleSelect}>
          <InstanceTile inst={inst} />
        </RowLead>
        <strong>{inst.name}</strong>
        {session && <SessionChip session={session} />}
      </span>
      <span class="cp-library-cell">
        {inst.version_display.loader_label}
        {inst.version_display.loader_version_label ? ` ${inst.version_display.loader_version_label}` : ''}
      </span>
      <span class="cp-library-num">{inst.version_display.minecraft_label}</span>
      <span class="cp-library-cell">{inst.last_played_at ? fmtRelative(inst.last_played_at) : null}</span>
      <span class="cp-library-acts">
        <InstanceAction inst={inst} />
        <RowMenu label={`Actions for ${inst.name}`} onOpen={onContextMenu} />
      </span>
    </div>
  );
}

export function InstancesView(): JSX.Element {
  const [view, setView] = useState(local.instancesAs);
  const [q, setQ] = useState('');
  const all = instances.value;
  const query = q.trim().toLowerCase();
  const filtered = all.filter((i) => i.name.toLowerCase().includes(query));
  const selection = useSelection(
    filtered,
    useCallback((inst: EnrichedInstance) => inst.id, []),
  );

  const openMenu = (e: MouseEvent, inst: EnrichedInstance): void => {
    openContextMenu(e, [
      selectionMenuItem(selection, inst.id),
      { divider: true, label: '', onSelect: () => undefined },
      ...instanceMenuItems(inst),
    ]);
  };

  return (
    <div class="cp-view-page cp-library">
      <header class="cp-library-head">
        <h1 class="cp-h1">Instances</h1>
        <span class="cp-head-fill" />
        <Input value={q} onChange={setQ} placeholder="Search instances" icon="search" />
        <Segmented<'grid' | 'list'>
          value={view}
          onChange={(next) => {
            setView(next);
            local.instancesAs = next;
            saveLocalState();
          }}
          ariaLabel="Library view"
          options={[
            { value: 'grid', label: 'Grid' },
            { value: 'list', label: 'List' },
          ]}
        />
        <Button size="lg" icon="plus" onClick={openCreate}>
          New instance
        </Button>
      </header>

      <PendingRemovalsNotice />
      {filtered.length === 0 ? (
        <Empty
          title={q ? 'No matches' : 'No instances yet'}
          actions={
            !q && (
              <>
                <Button icon="plus" onClick={openCreate}>
                  New instance
                </Button>
                <Button variant="secondary" icon="copy" onClick={() => navigate({ name: 'import' })}>
                  Bring instances over
                </Button>
              </>
            )
          }
        >
          {q ? 'Try a different search term.' : 'Create one, or bring yours over from another launcher.'}
        </Empty>
      ) : view === 'grid' ? (
        <div class="cp-covers" data-settles ref={(list) => settleChildren(list)}>
          {filtered.map((i) => (
            <InstanceCard
              key={i.id}
              inst={i}
              selected={selection.isSelected(i.id)}
              onToggleSelect={() => selection.toggle(i.id)}
              onContextMenu={(e) => openMenu(e, i)}
            />
          ))}
          <NewInstanceCard />
        </div>
      ) : (
        <div class="cp-table cp-library-table">
          <div class="cp-tr cp-th">
            <span>Name</span>
            <span>Loader</span>
            <span>Minecraft</span>
            <span>Last played</span>
            <span />
          </div>
          {filtered.map((i) => (
            <ListRow
              key={i.id}
              inst={i}
              selected={selection.isSelected(i.id)}
              onToggleSelect={() => selection.toggle(i.id)}
              onContextMenu={(e) => openMenu(e, i)}
            />
          ))}
        </div>
      )}
      <SelectionActionTray
        selection={selection}
        itemLabel="instance"
        actions={[
          {
            label: 'Delete',
            icon: 'trash',
            danger: true,
            onClick: () => void deleteInstancesFlow(selection.selectedItems, selection.clear),
          },
        ]}
      />
    </div>
  );
}
