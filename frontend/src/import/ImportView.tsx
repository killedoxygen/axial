import type { ComponentChildren, JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { navigate } from '../app/route';
import { LOADER_LABELS, loaderKeyFromWire } from '../create/defaults';
import { InstanceAction } from '../instances/InstanceAction';
import { instances } from '../instances/state';
import { hasNativeDesktopRuntime } from '../platform/native';
import { Art } from '../ui/Art';
import { Button, Empty, Fact, IconButton, Meter, Notice, Ring } from '../ui/Atoms';
import { showChoice } from '../ui/Dialog';
import { FloatingTray, FloatingTrayLabel } from '../ui/FloatingTray';
import { Icon } from '../ui/Icons';
import { openOnKey } from '../ui/InstanceCard';
import { InstanceTile, type VisualInstance } from '../ui/InstanceVisual';
import { Item } from '../ui/Item';
import { SelectionCheckbox } from '../ui/SelectionActionTray';
import { selectionToggleLabel } from '../ui/selection';
import { fmtRelative, formatBytes, plural } from '../ui/format';
import { glideThumb } from '../ui/motion';
import { importPictureUrl } from './api';
import { LauncherMark } from './launchers';
import {
  bringOver,
  brought,
  cameOver,
  current,
  importing,
  look,
  lookInFolder,
  openImport,
  outcome,
  stayedBehind,
  stop,
} from './state';
import type { ImportInstance } from '../generated/ImportInstance';
import type { ImportState } from '../generated/ImportState';
import type { Launcher } from '../generated/Launcher';

export function ImportView(): JSX.Element {
  useEffect(() => void openImport(), []);
  const state = importing.value;
  if (!state) return <Page />;
  return brought(state).length ? <Brought state={state} /> : <Choose state={state} />;
}

function Page({
  note,
  actions,
  children,
}: {
  note?: string;
  actions?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <div class="cp-view-page cp-im">
      <header class="cp-im-head">
        <h1 class="cp-h1">Bring instances over</h1>
        <span class="cp-head-fill" />
        {actions}
      </header>
      {note && <p class="cp-im-note">{note}</p>}
      {children}
    </div>
  );
}

/** Its picture in the other launcher, or the tile it gets here. */
function Look({ one, instance }: { one: ImportInstance; instance?: VisualInstance }): JSX.Element {
  return (
    <Art url={one.picture ? importPictureUrl(one.id) : undefined}>
      <InstanceTile
        inst={
          instance ?? {
            id: '',
            name: one.name,
            version_id: '',
            art_seed: 0,
            version_display: { loader_key: one.loader_key },
          }
        }
      />
    </Art>
  );
}

const loaderLabel = ({ loader_key, loader_version }: ImportInstance): string =>
  [LOADER_LABELS[loaderKeyFromWire(loader_key)], loader_version].filter(Boolean).join(' ');

function Choose({ state }: { state: ImportState }): JSX.Element {
  const [launcher, setLauncher] = useState<Launcher | null>(null);
  // Someone new to Axial moves in completely; later one or two are added.
  const [marked, setMarked] = useState<ReadonlySet<number> | null>(null);
  const { looking, launchers, free_bytes: free, folder_problem: folderProblem } = state;
  const available = state.instances.filter((one) => !one.problem);
  const picks = available.filter((one) => (marked ? marked.has(one.id) : instances.value.length === 0));
  const isPicked = (one: ImportInstance): boolean => picks.includes(one);
  const from = (id: Launcher | null): ImportInstance[] => state.instances.filter((one) => !id || one.launcher === id);
  const shown = from(launcher);
  const tabs = launchers.filter((one) => from(one.launcher).length);
  const open = shown.filter((one) => !one.problem);
  const mark = (ones: ImportInstance[], on: boolean): void => {
    const others = picks.filter((one) => !ones.includes(one));
    setMarked(new Set([...others, ...(on ? ones : [])].map((one) => one.id)));
  };

  const start = async (): Promise<void> => {
    const ids = picks.map((one) => one.id);
    const own = picks.filter((one) => one.java_arguments);
    if (!own.length) return bringOver(ids, false);
    const which = own.length === 1 ? `${own[0]?.name} has` : `${own.length} of these instances have`;
    const answer = await showChoice(
      `${which} Java arguments you set yourself. Axial already picks good ones, and keeping yours turns off its faster start.`,
      [
        { value: 'keep', label: 'Keep them' },
        { value: 'leave', label: 'Leave them out', variant: 'primary' },
      ],
      { title: 'Keep your Java arguments?' },
    );
    if (answer) await bringOver(ids, answer === 'keep');
  };

  const chooseFolder = (variant: 'primary' | 'secondary'): JSX.Element | false =>
    hasNativeDesktopRuntime() && (
      <Button variant={variant} icon="folder" disabled={looking} onClick={() => void lookInFolder()}>
        Choose a folder
      </Button>
    );
  const problems = [
    ...launchers.filter((one) => one.problem).map((one) => ({ title: `${one.name} can't be read`, text: one.problem })),
    ...(folderProblem ? [{ title: folderProblem, text: 'Choose the folder of a launcher or of one instance.' }] : []),
  ].map(({ title, text }) => (
    <Notice key={title} tone="warn" title={title}>
      <p>{text}</p>
    </Notice>
  ));

  if (!state.instances.length && looking) return <Page note="Looking for your other launchers" />;
  if (!state.instances.length) {
    return (
      <Page>
        {problems}
        <Empty
          title="No other launchers found"
          actions={
            <>
              {chooseFolder('primary')}
              <Button variant="secondary" icon="refresh" onClick={() => void look()}>
                Look again
              </Button>
            </>
          }
        >
          Axial looked where Prism Launcher, CurseForge, the Modrinth App and many others keep their instances.
          {hasNativeDesktopRuntime() && ' If yours is somewhere else, choose its folder.'}
        </Empty>
      </Page>
    );
  }

  return (
    <Page
      note="Axial makes copies. Your other launchers keep everything."
      actions={
        <>
          {chooseFolder('secondary')}
          <IconButton icon="refresh" tooltip="Look again" disabled={looking} onClick={() => void look()} />
        </>
      }
    >
      {problems}
      {tabs.length > 1 && (
        <div class="cp-tabs" role="tablist" aria-label="Launchers">
          <span class="cp-thumb" aria-hidden="true" ref={(thumb) => glideThumb(thumb)} />
          {[null, ...tabs].map((tab) => {
            const id = tab?.launcher ?? null;
            return (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={launcher === id}
                data-active={launcher === id}
                onClick={() => setLauncher(id)}
              >
                <span class="cp-tab-icon">
                  {id ? <LauncherMark launcher={id} /> : <Icon name="cube" size={15} stroke={1.8} />}
                </span>
                <span class="cp-tab-label">{tab?.name ?? 'All'}</span>
                <span class="cp-tab-count">{from(id).length}</span>
              </button>
            );
          })}
        </div>
      )}
      <div class="cp-table cp-im-table">
        <div class="cp-tr cp-th">
          <SelectionCheckbox
            selected={open.length > 0 && open.every(isPicked)}
            mixed={open.some(isPicked) && !open.every(isPicked)}
            label={selectionToggleLabel(open.every(isPicked), 'all')}
            onToggle={() => mark(open, !open.every(isPicked))}
          />
          <span>Name</span>
          <span>Loader</span>
          <span>Minecraft</span>
          <span>Mods</span>
          <span>Worlds</span>
          <span>Size</span>
          <span>Last played</span>
        </div>
        {shown.map((one) => (
          <ChoiceRow
            key={one.id}
            one={one}
            from={launchers.find((from) => from.launcher === one.launcher)?.name}
            picked={isPicked(one)}
            onToggle={() => mark([one], !isPicked(one))}
          />
        ))}
      </div>
      {picks.length > 0 && (
        <FloatingTray reserveSpace class="cp-im-tray">
          <FloatingTrayLabel>{plural(picks.length, 'instance', 'instances')}</FloatingTrayLabel>
          <span class="cp-facts">
            <Fact>{formatBytes(picks.reduce((sum, one) => sum + (one.bytes ?? 0), 0))}</Fact>
            {free !== null && <Fact>{formatBytes(free)} free</Fact>}
          </span>
          <Button variant="ghost" size="sm" icon="x" onClick={() => mark(picks, false)}>
            Clear
          </Button>
          <Button size="sm" icon="copy" busy={looking} disabled={looking} onClick={() => void start()}>
            Bring over
          </Button>
        </FloatingTray>
      )}
    </Page>
  );
}

function ChoiceRow({
  one,
  from,
  picked,
  onToggle,
}: {
  one: ImportInstance;
  from?: string;
  picked: boolean;
  onToggle: () => void;
}): JSX.Element {
  const { problem } = one;
  return (
    <div
      class="cp-tr"
      data-press={problem === null}
      data-selected={picked}
      data-off={problem !== null}
      onClick={problem ? undefined : onToggle}
    >
      {problem ? (
        <span />
      ) : (
        <SelectionCheckbox
          selected={picked}
          label={selectionToggleLabel(picked, one.name)}
          onToggle={(event) => {
            event.stopPropagation();
            onToggle();
          }}
        />
      )}
      <Item
        art={<Look one={one} />}
        title={one.name}
        tip={one.name}
        warn={problem !== null}
        line={
          problem ?? (
            <>
              <LauncherMark launcher={one.launcher} /> {from}
            </>
          )
        }
      />
      <Fact>{one.minecraft && loaderLabel(one)}</Fact>
      <Fact>{one.minecraft}</Fact>
      <Fact>{one.mods || null}</Fact>
      <Fact>{one.worlds || null}</Fact>
      <Fact>{one.bytes !== null && formatBytes(one.bytes)}</Fact>
      <Fact>{one.last_played && fmtRelative(one.last_played)}</Fact>
    </div>
  );
}

function Brought({ state }: { state: ImportState }): JSX.Element {
  const all = brought(state);
  const came = all.filter(cameOver).length;
  const total = all.reduce((sum, one) => sum + (one.bytes ?? 0), 0);
  const copied = all.reduce((sum, { bytes, progress }) => {
    if (progress.state === 'copying') return sum + progress.copied;
    return progress.state === 'waiting' ? sum : sum + (bytes ?? 0);
  }, 0);
  return (
    <Page
      note={state.copying ? 'You can keep using Axial while this runs.' : `${outcome(came, all.length - came)}.`}
      actions={
        !state.copying && (
          <>
            <Button variant="secondary" busy={state.looking} disabled={state.looking} onClick={() => void look()}>
              Bring more over
            </Button>
            <Button onClick={() => navigate({ name: 'instances' })}>Open instances</Button>
          </>
        )
      }
    >
      <div class="cp-rows">
        {all.map((one) => (
          <BroughtRow key={one.id} one={one} copying={state.copying} />
        ))}
      </div>
      {state.copying && (
        <FloatingTray reserveSpace class="cp-im-tray">
          <FloatingTrayLabel>
            Bringing over {current(all)} of {all.length}
          </FloatingTrayLabel>
          <span class="cp-im-run">
            <Meter value={total ? (copied / total) * 100 : 0} height={6} ariaLabel="Copied" />
          </span>
          <Fact>
            {formatBytes(copied)} of {formatBytes(total)}
          </Fact>
          <Button size="sm" variant="secondary" onClick={() => void stop()}>
            Stop
          </Button>
        </FloatingTray>
      )}
    </Page>
  );
}

function status({ notes, problem, progress }: ImportInstance): string[] {
  switch (progress.state) {
    case 'waiting':
      return ['Waiting'];
    case 'copying': {
      const { copied, total } = progress;
      return [copied ? `Copying ${formatBytes(copied)} of ${formatBytes(total)}` : 'Preparing'];
    }
    case 'stopped':
      return ['Stopped'];
    case 'failed':
      return problem ? [problem] : [];
    default:
      return notes;
  }
}

function BroughtRow({ one, copying }: { one: ImportInstance; copying: boolean }): JSX.Element {
  const { progress } = one;
  const instance =
    progress.state === 'done' ? instances.value.find(({ id }) => id === progress.instance_id) : undefined;
  const open = instance && ((): void => navigate({ name: 'instance', id: instance.id }));
  return (
    <div
      class="cp-row"
      data-off={progress.state === 'waiting'}
      role={open && 'button'}
      tabIndex={open && 0}
      onClick={open}
      onKeyDown={open && ((event) => openOnKey(event, open))}
    >
      <Item
        art={
          <>
            <Look one={one} instance={instance} />
            {progress.state === 'copying' && (
              <Ring progress={progress.copied ? (progress.copied / progress.total) * 100 : null} size={40} edge={11} />
            )}
          </>
        }
        title={instance?.name ?? one.name}
        warn={progress.state === 'failed'}
        wrap
        line={status(one).join(' ')}
      >
        <Fact>{[loaderLabel(one), one.minecraft].filter(Boolean).join(' ')}</Fact>
      </Item>
      <span class="cp-acts">
        {instance && <InstanceAction inst={instance} />}
        {stayedBehind(one) && (
          <Button size="sm" variant="ghost" icon="refresh" disabled={copying} onClick={() => void bringOver([one.id])}>
            Try again
          </Button>
        )}
      </span>
    </div>
  );
}
