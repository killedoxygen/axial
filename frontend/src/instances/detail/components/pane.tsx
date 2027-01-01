import type { ComponentChildren, HTMLAttributes, JSX, Ref } from 'preact';
import { IconButton, Notice } from '../../../ui/Atoms';
import { Toolbar } from '../../../ui/Page';
import type { LoadState } from '../resources';
import { PaneDoing, PaneRefusal, ResourceStatus } from './resource-bits';

/** Every tab has this frame, so nothing moves when the tab changes or its content arrives. */
export function Pane({
  instanceId,
  bar,
  state,
  noun,
  onRetry,
  note,
  surface,
  children,
}: {
  instanceId: string;
  /** The toolbar. A pane with nothing in it has none. */
  bar?: JSX.Element | false;
  /** The listing behind the pane, while its wait or its refusal is worth a line. */
  state?: LoadState<unknown> | false;
  /** What the listing holds: "mods", "files". */
  noun?: string;
  onRetry: () => void;
  /** A refusal that is not the listing's own. */
  note?: string;
  /** The pane's own element, for panes that take dropped files. */
  surface?: HTMLAttributes<HTMLDivElement> & { ref?: Ref<HTMLDivElement>; 'data-drop-state'?: string };
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <div class="cp-pane" {...surface}>
      {bar}
      {state && <ResourceStatus state={state} noun={noun} onRetry={onRetry} />}
      <PaneRefusal instanceId={instanceId} />
      {note && <Notice tone="err" role="alert" title={note} />}
      {children}
    </div>
  );
}

/**
 * The pane's own controls, what is being done to the files, a fact about the list, then refresh,
 * the folder and the pane's tools.
 */
export function PaneBar({
  instanceId,
  children,
  fact,
  onRefresh,
  onOpenFolder,
  folderTip = 'Open folder',
  tools,
}: {
  instanceId: string;
  children?: ComponentChildren;
  fact?: ComponentChildren;
  onRefresh: () => void;
  onOpenFolder: () => void;
  folderTip?: string;
  tools?: ComponentChildren;
}): JSX.Element {
  return (
    <Toolbar
      tools={
        <>
          {fact}
          <IconButton icon="refresh" tooltip="Refresh" onClick={() => onRefresh()} />
          <IconButton icon="folder" tooltip={folderTip} onClick={() => onOpenFolder()} />
          {tools}
        </>
      }
    >
      {children}
      <PaneDoing instanceId={instanceId} />
    </Toolbar>
  );
}
