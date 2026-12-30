import type { JSX } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { Button, Chip, IconButton, Ring } from '../ui/Atoms';
import { VersionChips } from '../ui/InstanceState';
import { Art } from '../ui/Art';
import { Item } from '../ui/Item';
import { Icon } from '../ui/Icons';
import { Popover } from '../ui/Popover';
import { Tray } from '../ui/Tray';
import { plural } from '../ui/format';
import type { ContentKind } from '../generated/ContentKind';
import type { ResolutionPlan } from '../generated/ResolutionPlan';
import type { ResolutionSelection } from '../generated/ResolutionSelection';
import { navigate } from '../app/route';
import { tellQueued } from './actions';
import { type Fit, recheck, staging } from './fit';
import { loaderAlong } from './in-instance';
import { InstallConflictSheet, useInstallFlow } from './install-flow';
import { createEach, openStaged, type StagedPack } from './make';
import { InstanceTargetPicker, KIND_ICON, KIND_NOUN, tagLabel } from './shared';
import { clearTray, selectionOf, targetInstance, tray, unstage, unstageAll, type TrayItem } from './state';

const PREVIEW_LIMIT = 5;
const KIND_ORDER: ContentKind[] = ['modpack', 'mod', 'resource_pack', 'shader_pack'];

/** Why a pick that is not a pack would be left out, if it would. */
function leftOut(item: TrayItem, packs: StagedPack[], fit: Fit | null): { label: string; why: string } | null {
  if (fit) {
    return fit.drops?.has(item.canonical_id)
      ? { label: 'Will not fit', why: `No version for ${fit.loaderLabel} ${fit.gameVersion}` }
      : null;
  }
  const known = packs.filter((pack) => pack.fit?.drops);
  const taking = known.filter((pack) => !pack.fit!.drops!.has(item.canonical_id));
  if (known.length === 0 || taking.length === known.length) return null;
  return {
    label: taking.length === 0 ? 'Fits no pack' : `Fits ${taking.length} of ${known.length}`,
    why:
      taking.length === 0
        ? 'None of your modpacks has a version of this'
        : `Goes into ${taking.map((pack) => pack.item.title).join(', ')}`,
  };
}

/** Queued picks are no longer picked. */
function queued(taken: ResolutionSelection[], plan?: ResolutionPlan): void {
  tellQueued(plural(taken.length, 'pick', 'picks'), plan);
  unstageAll(taken);
}

/**
 * The picks, read left to right: what they are (open it to review), what it runs on, then the one way to make it
 * real. Packs each become an instance and take the other picks that fit; with no pack the picks make one instance
 * or go into an existing one.
 */
export function Picks(): JSX.Element | null {
  const items = tray.value;
  const instance = targetInstance.value;
  const flow = useInstallFlow(instance?.id);
  const { packs, extras, fit, candidates, pending, apart, error } = staging.value;
  const [reviewing, setReviewing] = useState(false);
  const [working, setWorking] = useState(false);
  const itemsRef = useRef<HTMLButtonElement>(null);
  if (items.length === 0) return null;

  const hidden = items.length - PREVIEW_LIMIT;
  const ordered = [...items].sort((a, b) => KIND_ORDER.indexOf(a.kind) - KIND_ORDER.indexOf(b.kind));
  // A pack's instance takes the picks that fit it, so it waits for that to be known. Picks alone go to a form
  // that checks them itself.
  const ready = packs.every((pack) => pack.target) && (packs.length === 0 || !error);
  const busy = flow.busy || working;
  const count = plural(items.length, 'pick', 'picks');
  const minecraft = instance?.version_display.minecraft_label;
  const loaders = candidates.filter(({ game_version }) => game_version === minecraft).map(({ loader }) => loader);
  const along =
    instance && extras.some(({ kind }) => kind === 'mod') && loaderAlong(instance, { kind: 'mod', loaders });

  const addToInstance = async (): Promise<void> => {
    const taken = extras.map(selectionOf);
    setWorking(true);
    const outcome = await flow.add(taken, plural(taken.length, 'pick', 'picks'), along || undefined);
    setWorking(false);
    if (outcome.status === 'queued') queued(taken, outcome.plan);
  };
  const createAll = (): void => {
    setWorking(true);
    void createEach(packs, extras).finally(() => setWorking(false));
  };

  return (
    <>
      <Tray
        name={count}
        label={
          <button
            ref={itemsRef}
            type="button"
            class="cp-picks"
            aria-haspopup="dialog"
            aria-expanded={reviewing}
            title="Review your picks"
            onClick={() => setReviewing((value) => !value)}
          >
            {ordered.slice(0, PREVIEW_LIMIT).map((item) => (
              <Art key={item.canonical_id} url={item.icon_url} icon={KIND_ICON[item.kind]} size={24} />
            ))}
            {hidden > 0 && <span class="cp-unit">+{hidden}</span>}
            <span>{count}</span>
            <Icon name="chevron-up" size={13} stroke={2.2} />
          </button>
        }
        facts={
          instance ? (
            along && <Chip icon="puzzle">Adds {tagLabel(along)}</Chip>
          ) : (
            <span class="cp-facts" aria-live="polite">
              {pending ? (
                <Ring size={14} />
              ) : (
                <>
                  {fit && <VersionChips loader={fit.loaderLabel} minecraft={fit.gameVersion} />}
                  {packs.length > 1 && <Chip icon="stack">{packs.length} instances</Chip>}
                  {fit?.drops && fit.drops.size > 0 && (
                    <Chip tone="warn" icon="alert" title="Open your picks to see which">
                      {fit.drops.size} will not fit
                    </Chip>
                  )}
                  {error && (
                    <Chip tone="warn" icon="alert" title={error}>
                      Fit not checked
                    </Chip>
                  )}
                  {apart && (
                    <Chip tone="warn" icon="alert" title="No loader and Minecraft version runs all of these">
                      No shared version
                    </Chip>
                  )}
                </>
              )}
            </span>
          )
        }
        quiet={
          <>
            {!instance && error && !pending && (
              <Button variant="ghost" title="See again what fits" onClick={recheck}>
                Try again
              </Button>
            )}
            <Button variant="ghost" onClick={clearTray} disabled={busy}>
              Clear
            </Button>
          </>
        }
      >
        {instance ? (
          <Button
            icon="plus"
            busy={working}
            disabled={busy || extras.length === 0}
            title={extras.length === 0 ? 'A modpack becomes an instance of its own' : undefined}
            onClick={() => void addToInstance()}
          >
            Install into {instance.name}
          </Button>
        ) : (
          <>
            {packs.length === 0 && <InstanceTargetPicker onPick={(id) => navigate({ name: 'discover', target: id })} />}
            {packs.length > 1 ? (
              <Button icon="plus" busy={working} disabled={busy || pending || !ready} onClick={createAll}>
                Create {packs.length} instances
              </Button>
            ) : (
              <Button icon="plus" disabled={busy || !ready} onClick={() => openStaged(packs[0], extras)}>
                Create instance
              </Button>
            )}
          </>
        )}
      </Tray>

      {reviewing && (
        <Popover
          anchor={itemsRef}
          onDismiss={() => setReviewing(false)}
          gap={10}
          maxHeight={420}
          class="cp-pop cp-picks-list"
          role="dialog"
          aria-label="Your picks"
        >
          {ordered.map((item) => {
            const pack = packs.find((entry) => entry.item === item);
            const out = pack || instance ? null : leftOut(item, packs, fit);
            return (
              <div key={item.canonical_id} class="cp-row cp-row--sm" data-off={out !== null}>
                <Item art={<Art url={item.icon_url} icon={KIND_ICON[item.kind]} />} title={item.title} tip={item.title}>
                  <Chip>{tagLabel(KIND_NOUN[item.kind])}</Chip>
                </Item>
                {item.version_label && <Chip title="Pinned to this version">{item.version_label}</Chip>}
                {pack?.fit && <VersionChips loader={pack.fit.loaderLabel} minecraft={pack.fit.gameVersion} />}
                {out && (
                  <Chip tone="warn" icon="alert" title={out.why}>
                    {out.label}
                  </Chip>
                )}
                <IconButton
                  icon="x"
                  tooltip={`Remove ${item.title}`}
                  disabled={busy}
                  onClick={() => {
                    if (items.length === 1) setReviewing(false);
                    unstage(item.canonical_id);
                  }}
                />
              </div>
            );
          })}
        </Popover>
      )}
      <InstallConflictSheet flow={flow} onQueued={queued} />
    </>
  );
}
