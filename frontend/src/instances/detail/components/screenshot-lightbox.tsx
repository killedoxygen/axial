import type { JSX } from 'preact';
import { IconButton } from '../../../ui/Atoms';
import { Viewer } from '../../../ui/Viewer';
import { formatBytes, fmtRelative } from '../../../ui/format';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { InstanceScreenshotInfo } from '../../../generated/InstanceScreenshotInfo';
import { deleteScreenshots, renameScreenshot, screenshotFileUrl } from '../screenshot-actions';
import { resourceMutationState } from '../bulk-actions';
import { PaneDoing, PaneRefusal } from './resource-bits';

export function ScreenshotLightbox({
  inst,
  shots,
  name,
  onSelect,
  onClose,
  onRename,
  onRefresh,
}: {
  inst: EnrichedInstance;
  shots: InstanceScreenshotInfo[];
  name: string;
  onSelect: (name: string) => void;
  onClose: () => void;
  onRename: (shot: InstanceScreenshotInfo, newName: string) => void;
  onRefresh: () => void;
}): JSX.Element | null {
  const index = shots.findIndex((shot) => shot.name === name);
  const busy = resourceMutationState(inst.id).status === 'pending';
  const shot = shots[index];
  if (!shot) return null;

  const rename = (): void => {
    void renameScreenshot(inst, shot.name, (newName) => {
      onRename(shot, newName);
    });
  };
  const remove = (): void => {
    const fallback = (shots[index + 1] ?? shots[index - 1])?.name;
    void deleteScreenshots(
      inst,
      [shot],
      () => {
        onRefresh();
        if (fallback) onSelect(fallback);
        else onClose();
      },
      onRefresh,
    );
  };

  return (
    <Viewer
      title={shot.name}
      line={`${formatBytes(shot.size)}, ${fmtRelative(shot.modified_at)}`}
      pictures={shots.map((one) => screenshotFileUrl(inst, one.name))}
      at={index}
      onStep={(at) => onSelect(shots[at]!.name)}
      onClose={onClose}
      tools={
        <>
          <PaneDoing instanceId={inst.id} />
          <IconButton icon="edit" tooltip="Rename" disabled={busy} onClick={rename} />
          <IconButton icon="trash" danger tooltip="Delete" disabled={busy} onClick={remove} />
        </>
      }
    >
      <PaneRefusal instanceId={inst.id} />
    </Viewer>
  );
}
