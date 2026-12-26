import type { ComponentChildren, JSX } from 'preact';
import { allowMods, closeFault, isCrash, resetSettings, startSearch, stopSearch } from '../../../activity/state';
import { navigate } from '../../../app/route';
import { clearFilters, kind, query } from '../../../discover/state';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { Fault } from '../../../generated/Fault';
import type { FaultMod } from '../../../generated/FaultMod';
import type { FixStep } from '../../../generated/FixStep';
import type { MissingNeed } from '../../../generated/MissingNeed';
import type { ModChange } from '../../../generated/ModChange';
import { launchGame } from '../../../launch/controller';
import { Art } from '../../../ui/Art';
import { Button, Count, Notice } from '../../../ui/Atoms';
import { resourceMutationState } from '../bulk-actions';
import {
  applyModUpdates,
  cachedModProvenance,
  installModVersions,
  setModEnabled,
  setModsEnabled,
  updateFor,
} from '../mod-actions';
import { versionLabel, versionText } from '../version-label';
import type { EntryView } from './entries';
import { faultWords, isMisfit, listed, neededOf } from '../../../activity/fault-words';

const nothing = (): void => {};
/** A version as the list shows it. */
const versionIn =
  (inst: EnrichedInstance) =>
  (raw: string): string =>
    versionText(versionLabel(raw, inst.version_display.minecraft_label));
const several = (count: number): JSX.Element | undefined => (count > 1 ? <Count>{count}</Count> : undefined);

/** Takes mods out of the game. The files stay, and the list can enable them again. */
function Disable({
  inst,
  mods,
  named = false,
}: {
  inst: EnrichedInstance;
  mods: FaultMod[];
  /** Beside another one, so the button says which mod it means. */
  named?: boolean;
}): JSX.Element {
  // The mods that need it go with it.
  const count = mods.length === 1 ? 1 + mods[0]!.needed_by : mods.length;
  const files = mods.map((mod) => ({ name: mod.file, enabled: true }));
  return (
    <Button
      size="sm"
      variant="off"
      icon="power"
      trailing={named ? undefined : several(count)}
      title={`Disable ${listed(mods.map((mod) => mod.name))}`}
      disabled={resourceMutationState(inst.id).status === 'pending'}
      onClick={() =>
        void (files.length === 1
          ? setModEnabled(inst, files[0]!, nothing, mods[0]!.name)
          : setModsEnabled(inst, files, false, nothing))
      }
    >
      <span class="cp-notice-name">{named ? mods[0]!.name : 'Disable'}</span>
    </Button>
  );
}

function FaultActions({
  inst,
  fault,
  onOpenSettings,
}: {
  inst: EnrichedInstance;
  fault: Fault;
  onOpenSettings: () => void;
}): JSX.Element | null {
  const provenance = cachedModProvenance(inst.id);
  const busy = resourceMutationState(inst.id).status === 'pending';
  const version = versionIn(inst);
  const { state } = fault;

  const search = (label: string): JSX.Element | null =>
    fault.search && (
      <Button size="sm" variant="soft" icon="search" onClick={() => void startSearch(inst.id)}>
        {label}
      </Button>
    );
  const reset = (
    <Button
      size="sm"
      variant="soft"
      icon="reset"
      title="Use fresh settings. The current ones are kept."
      onClick={() => void resetSettings(inst.id)}
    >
      Reset
    </Button>
  );
  const settings = (
    <Button size="sm" variant="soft" icon="settings" onClick={onOpenSettings}>
      Settings
    </Button>
  );

  const update = (mods: FaultMod[]): JSX.Element | false => {
    const found = mods.flatMap((mod) => updateFor(provenance, provenance?.entries.get(mod.file)) ?? []);
    const [first] = found;
    if (!first || found.length < mods.length) return false;
    const names = listed(mods.map((mod) => mod.name));
    const to = version(first.latest_version_number);
    return (
      <Button
        size="sm"
        variant="soft"
        icon="arrow-up"
        trailing={several(found.length)}
        title={found.length === 1 ? `Update ${names} to ${to}` : `Update ${names}`}
        disabled={busy}
        onClick={() => void applyModUpdates(inst, found)}
      >
        {found.length === 1 ? to : 'Update'}
      </Button>
    );
  };
  /** The version that ran before the mod was updated. */
  const back = ({ name, before }: ModChange, named = false): JSX.Element | false => {
    if (!before?.version) return false;
    const to = version(before.version);
    return (
      <Button
        key={name}
        size="sm"
        variant="soft"
        icon="undo"
        title={`Go back to ${name} ${to}`}
        disabled={busy}
        onClick={() =>
          void installModVersions(
            inst,
            [{ canonical_id: before.canonical_id, kind: 'mod', version_id: before.version_id }],
            `${name} ${to} queued`,
          )
        }
      >
        {named ? <span class="cp-notice-name">{name}</span> : to}
      </Button>
    );
  };
  const backOf = (mods: FaultMod[]): JSX.Element | false => {
    const change = mods.length === 1 && fault.changes.find((change) => change.file === mods[0]!.file);
    return change ? back(change) : false;
  };
  /** No mod could be named, but these are the only ones that are different since it last ran well. */
  const undo = (): (JSX.Element | false)[] | null =>
    fault.changes.length === 0 || fault.changes.length > 2
      ? null
      : fault.changes.map((change) =>
          change.before ? (
            back(change, true)
          ) : (
            <Disable key={change.file} inst={inst} mods={[{ ...change, needed_by: 0 }]} named />
          ),
        );
  const fixed = (steps: FixStep[]): JSX.Element => {
    const [first] = steps;
    const names = listed(steps.map((step) => `${step.title} ${version(step.version)}`));
    return (
      <Button
        size="sm"
        variant="soft"
        icon="arrow-up"
        trailing={several(steps.length)}
        title={`Install ${names}`}
        disabled={busy}
        onClick={() =>
          void installModVersions(
            inst,
            steps.map((step) => ({ canonical_id: step.canonical_id, kind: 'mod', version_id: step.version_id })),
            steps.length === 1 ? `${first!.title} update queued` : `${steps.length} mod updates queued`,
          )
        }
      >
        {steps.length === 1 ? version(first!.version) : 'Update'}
      </Button>
    );
  };
  /** Installing a mod again brings what it needs. */
  const missing = (needs: MissingNeed[]): JSX.Element => {
    const askerOf = (need: MissingNeed) => need.asker && provenance?.entries.get(need.asker.file);
    const versions = new Map(needs.flatMap((need) => askerOf(need) ?? []).map((entry) => [entry.canonical_id, entry]));
    const unknown = needs.find((need) => !askerOf(need));
    if (unknown) {
      const name = neededOf(unknown);
      return (
        <Button
          size="sm"
          variant="soft"
          icon="compass"
          title={`Look for ${name} in Discover`}
          onClick={() => {
            clearFilters();
            kind.value = 'mod';
            query.value = name;
            navigate({ name: 'discover', target: inst.id });
          }}
        >
          Discover
        </Button>
      );
    }
    return (
      <Button
        size="sm"
        variant="soft"
        icon="plus"
        trailing={several(needs.length)}
        disabled={busy}
        onClick={() =>
          void installModVersions(
            inst,
            [...versions.values()].map(({ canonical_id, kind, version_id }) => ({ canonical_id, kind, version_id })),
            needs.length === 1 ? 'Mod queued' : `${needs.length} mods queued`,
          )
        }
      >
        Install
      </Button>
    );
  };

  switch (state.kind) {
    case 'reading':
    // The page itself offers to install them again.
    case 'damaged':
      return null;
    case 'dangerous':
      return (
        <>
          <Button
            size="sm"
            variant="soft"
            icon="check"
            title={`Start the game with ${state.mods.length > 1 ? 'them' : 'it'} anyway`}
            onClick={() => void allowMods(inst.id)}
          >
            Allow
          </Button>
          <Disable inst={inst} mods={state.mods} />
        </>
      );
    case 'needs': {
      if (!state.needs.some(isMisfit)) return missing(state.needs);
      const [need] = state.needs;
      if (state.needs.length > 1) {
        const askers = state.needs.flatMap((one) => one.asker ?? []);
        const unique = [...new Map(askers.map((mod) => [mod.file, mod])).values()];
        return unique.length > 0 ? <Disable inst={inst} mods={unique} /> : null;
      }
      // A file that others need as well stays, and the one that asks for more goes.
      const goes = need!.present && need!.present.needed_by === 0 ? need!.present : need!.asker;
      return (
        <>
          {need!.present ? update([need!.present]) : need!.asker && update([need!.asker])}
          {goes && <Disable inst={inst} mods={[goes]} />}
        </>
      );
    }
    case 'named': {
      if (state.reason === 'clash') return <Either inst={inst} mods={state.mods} />;
      return (
        <>
          {state.is_certain ? update(state.mods) || backOf(state.mods) : search('Check')}
          <Disable inst={inst} mods={state.mods} />
        </>
      );
    }
    case 'out_of_memory':
      return settings;
    case 'old_java':
      return (
        <>
          {settings}
          {state.mods.length > 0 && <Disable inst={inst} mods={state.mods} />}
        </>
      );
    case 'outside':
      return search('Find the mod');
    case 'unclear':
    case 'stopped':
      return search('Find the mod') ?? <>{undo()}</>;
    case 'searching':
      return (
        <Button size="sm" variant="soft" icon="stop" onClick={() => void stopSearch(inst.id)}>
          Stop
        </Button>
      );
    case 'found': {
      const isClash = state.groups.length === 1 && state.groups[0]!.length > 1;
      return (
        <>
          {state.fix.length > 0 ? fixed(state.fix) : !isClash && backOf(state.groups.flat())}
          {isClash ? (
            <Either inst={inst} mods={state.groups[0]!} />
          ) : (
            // One mod of each group is enough.
            <Disable inst={inst} mods={state.groups.map((group) => group[0]!)} />
          )}
        </>
      );
    }
    case 'settings':
      return (
        <>
          {reset}
          <Disable inst={inst} mods={[state.culprit]} />
        </>
      );
    case 'fine': {
      const undone = state.cause === 'faster_start' ? null : undo();
      if (undone) return <>{undone}</>;
      return (
        <Button size="sm" variant="soft" icon="play" onClick={() => void launchGame(inst.id)}>
          Launch
        </Button>
      );
    }
    case 'not_mods':
      return state.helps_fresh_settings ? reset : settings;
  }
}

/** The mods work without each other, so the player picks the one that goes. */
function Either({ inst, mods }: { inst: EnrichedInstance; mods: FaultMod[] }): JSX.Element {
  return (
    <>
      {mods.map((mod) => (
        <Disable key={mod.file} inst={inst} mods={[mod]} named />
      ))}
    </>
  );
}

/** What is known about a game that failed, and what the player can do about it. */
export function FaultNotice({
  inst,
  fault,
  onOpenSettings,
}: {
  inst: EnrichedInstance;
  fault: Fault;
  onOpenSettings: () => void;
}): JSX.Element {
  const { tone, title, lines } = faultWords(fault, versionIn(inst));
  const isSearching = fault.state.kind === 'searching';
  const details: ComponentChildren =
    !isSearching && fault.evidence.length > 0 ? fault.evidence.map((line, i) => <p key={i}>{line}</p>) : undefined;
  return (
    <Notice
      tone={tone}
      alarm={isCrash(fault)}
      title={title}
      actions={<FaultActions inst={inst} fault={fault} onOpenSettings={onOpenSettings} />}
      details={details}
      onDismiss={isSearching ? undefined : () => void closeFault(inst.id)}
    >
      {lines.map((line, i) => (
        <p key={i}>{line}</p>
      ))}
    </Notice>
  );
}

/** Every mod of the search. One that cannot be at fault goes dark where it stands, so nothing moves. */
export function SearchWall({ rows, left }: { rows: EntryView[]; left: string[] }): JSX.Element {
  const suspects = new Set(left);
  const shown = rows.filter((row) => !row.disabled);
  return (
    <div class="cp-search-wall" data-few={shown.length < 60 || undefined}>
      {shown.map((row) => (
        <span key={row.key} data-out={!suspects.has(row.key) || undefined} title={row.title}>
          <Art url={row.artUrl} icon="puzzle" size={shown.length < 60 ? 48 : 28} />
        </span>
      ))}
    </div>
  );
}
