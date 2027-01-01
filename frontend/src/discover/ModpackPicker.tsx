import type { JSX } from 'preact';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { getModpackFiles, installModpack } from '../content/api';
import { contentRevision } from '../content/activity';
import { formatBytes, plural } from '../ui/format';
import { showInstallNotice } from '../install/queue';
import { Button, Chip, Empty, Fact, Notice, Status } from '../ui/Atoms';
import { Art } from '../ui/Art';
import { Item } from '../ui/Item';
import { Dialog } from '../ui/Modal';
import { SelectionCheckbox } from '../ui/SelectionActionTray';
import { errMessage } from '../app/toast';
import type { ModpackFilesPlan } from '../generated/ModpackFilesPlan';
import { KIND_ICON, tagLabel } from './shared';

/** Mounted only while it is open, and anew for another target. */
export function ModpackPicker({
  instanceId,
  canonicalId,
  versionId,
  onClose,
}: {
  instanceId: string;
  canonicalId: string;
  versionId?: string;
  onClose: () => void;
}): JSX.Element {
  const revision = contentRevision.value;
  const refresh = useRef(0);
  const generation = refresh.current;
  const [loadedPlan, setPlan] = useState<{
    revision: number;
    generation: number;
    plan: ModpackFilesPlan;
  } | null>(null);
  const plan = loadedPlan?.revision === revision && loadedPlan.generation === generation ? loadedPlan.plan : null;
  /** Once the files were read, a later read keeps what is chosen. */
  const wasRead = useRef(false);
  const pending = useRef<object | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [submitError, setError] = useState('');
  const [planError, setPlanError] = useState('');
  const error = submitError || planError;
  const [busy, setBusy] = useState(false);

  useEffect(
    () => () => {
      pending.current = null;
    },
    [],
  );
  useEffect(() => {
    let cancelled = false;
    setPlan(null);
    setPlanError('');
    const current = (): boolean => !cancelled && contentRevision.value === revision && refresh.current === generation;
    void getModpackFiles(instanceId, canonicalId, versionId)
      .then((next) => {
        if (!current()) return;
        setPlan({ revision, generation, plan: next });
        const isFirst = !wasRead.current;
        wasRead.current = true;
        setSelected(
          (previous) =>
            new Set(
              next.files
                .filter(
                  (file) =>
                    file.compatible &&
                    !file.installed &&
                    // Only replaces another installed version if the player chooses
                    // it.
                    (isFirst ? !file.installed_version_id : previous.has(file.selection_id)),
                )
                .map((file) => file.selection_id),
            ),
        );
      })
      .catch((reason: unknown) => {
        if (current()) setPlanError(errMessage(reason));
      });
    return () => {
      cancelled = true;
    };
  }, [revision, generation]);

  const files = useMemo(() => plan?.files.filter((file) => file.compatible && !file.installed) ?? [], [plan]);
  const selectedBytes = files.reduce(
    (total, file) => total + (selected.has(file.selection_id) ? (file.size ?? 0) : 0),
    0,
  );
  // The mods of the pack bring its loader into an instance that has none.
  const newGame = files.some((file) => file.needs_loader && selected.has(file.selection_id))
    ? plan?.new_game
    : undefined;
  const selectedUpdates = files.filter((file) => file.installed_version_id && selected.has(file.selection_id)).length;

  const submit = async (): Promise<void> => {
    if (
      !plan ||
      selected.size === 0 ||
      busy ||
      pending.current ||
      contentRevision.value !== revision ||
      refresh.current !== generation
    )
      return;
    const submission = {};
    pending.current = submission;
    const current = (): boolean => pending.current === submission;
    setBusy(true);
    setError('');
    try {
      const accepted = await installModpack(instanceId, canonicalId, plan.version_id, {
        selectedFileIds: [...selected],
        includeOverrides: false,
        newGame: newGame?.version_id,
      });
      showInstallNotice(accepted);
      if (current()) onClose();
    } catch (reason) {
      if (current()) {
        refresh.current += 1;
        setPlan(null);
        setError(errMessage(reason));
      }
    } finally {
      if (current()) {
        pending.current = null;
        setBusy(false);
      }
    }
  };

  const allSelected = selected.size === files.length;
  const toggle = (id: string): void => {
    const next = new Set(selected);
    if (!next.delete(id)) next.add(id);
    setSelected(next);
  };

  return (
    <Dialog
      wide
      title={plan?.name ?? 'Choose pack files'}
      lead="Only files for this instance are shown. Files that a chosen one needs are added with it. The settings of the pack are not copied."
      busy={busy}
      onClose={onClose}
      quiet={
        files.length > 0 && (
          <>
            <Button
              variant="ghost"
              onClick={() => setSelected(allSelected ? new Set() : new Set(files.map((file) => file.selection_id)))}
            >
              {allSelected ? 'Clear' : 'Select all'}
            </Button>
            <span class="cp-facts">
              <Fact>{plural(selected.size, 'file', 'files')}</Fact>
              {selectedUpdates > 0 && <Fact>{plural(selectedUpdates, 'update', 'updates')}</Fact>}
              {selectedBytes > 0 && <Fact>{formatBytes(selectedBytes)}</Fact>}
            </span>
          </>
        )
      }
      actions={
        <Button busy={busy} onClick={() => void submit()} disabled={!plan || selected.size === 0 || busy}>
          {newGame ? `Add with ${tagLabel(newGame.loader_key)}` : 'Add selected'}
        </Button>
      }
    >
      {!plan && !error && <Status busy>Reading pack contents</Status>}
      {plan && files.length === 0 && (
        <Empty title="Nothing to add">This pack has no compatible files that are not already installed.</Empty>
      )}
      {files.map((file) => (
        <div class="cp-row" data-press="true" key={file.selection_id} onClick={() => toggle(file.selection_id)}>
          <SelectionCheckbox
            selected={selected.has(file.selection_id)}
            label={`Include ${file.title}`}
            onToggle={(event) => {
              event.stopPropagation();
              toggle(file.selection_id);
            }}
          />
          <Item art={<Art icon={KIND_ICON[file.kind]} />} title={file.title} line={file.filename} />
          {file.installed_version_id && <Chip>Other version installed</Chip>}
          {file.size != null && <Fact>{formatBytes(file.size)}</Fact>}
        </div>
      ))}
      {error && (
        <Notice tone="err" role="alert">
          <p>{error}</p>
        </Notice>
      )}
    </Dialog>
  );
}
