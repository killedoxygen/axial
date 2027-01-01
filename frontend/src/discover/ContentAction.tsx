import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { Button, Chip, Kbd, Ring } from '../ui/Atoms';
import { Icon } from '../ui/Icons';
import type { ContentVersion } from '../generated/ContentVersion';
import type { InstallState } from '../generated/InstallState';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { fits, loaderAlong, type Runnable, standing } from './in-instance';
import type { InstallFlow } from './install-flow';
import { createFromPack } from './make';
import { ModpackPicker } from './ModpackPicker';
import { gameLabel, tagLabel } from './shared';
import { stageContent, stagedItem, unstage } from './state';

interface Actionable extends Runnable {
  canonical_id: string;
  title: string;
  icon_url?: string;
  install_state?: InstallState;
}

/** Names the loader that comes along, so that nothing has to be asked afterwards. */
function withLoader(instance: EnrichedInstance, item: Runnable): string {
  const loader = loaderAlong(instance, item);
  return loader ? ` with ${tagLabel(loader)}` : '';
}

/** What Enter does to this item, for the list's key legend. */
export function actionVerb(item: Actionable, instance: EnrichedInstance | null): string | null {
  if (standing(instance, item)) return null;
  if (!instance) return stagedItem(item.canonical_id) ? 'remove pick' : 'pick';
  if (item.kind === 'modpack') return 'choose files';
  return fits(instance, item) ? `install${withLoader(instance, item)}` : null;
}

/**
 * What can be done with a piece of content, and then how far it is. With a target instance it is
 * installed there (a modpack opens to choose which of its files). With none it joins the picks, and
 * the bar asks where they go. `creates` turns a modpack straight into an instance. `version` pins
 * all of these to one version.
 */
export function ContentAction({
  item,
  version,
  instance,
  flow,
  lead = false,
  inHand = false,
  creates = false,
}: {
  item: Actionable;
  version?: ContentVersion;
  instance: EnrichedInstance | null;
  flow: InstallFlow;
  /** The page's main action rather than a row's. */
  lead?: boolean;
  /** Enter runs it: solid, with the key. */
  inHand?: boolean;
  /** A modpack becomes an instance here instead of joining the picks. */
  creates?: boolean;
}): JSX.Element {
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);
  const look = {
    variant: lead || inHand ? ('primary' as const) : ('secondary' as const),
    trailing: inHand ? <Kbd>Enter</Kbd> : undefined,
  };

  const stands = standing(instance, item, version?.id);
  if (instance && stands) {
    return (
      <span class="cp-discover-standing" title={stands === 'installed' ? `Already in ${instance.name}` : undefined}>
        {stands === 'installing' ? (
          <Ring size={13} />
        ) : (
          <Icon name={stands === 'installed' ? 'check' : 'clock'} size={13} stroke={stands === 'installed' ? 2.6 : 2} />
        )}
        {{ installing: 'Installing', queued: 'Queued', installed: 'Installed' }[stands]}
      </span>
    );
  }

  if (!instance && creates) {
    return (
      <Button
        {...look}
        icon="plus"
        busy={busy}
        title={version ? `Create an instance with ${version.version_number}` : undefined}
        onClick={() => {
          setBusy(true);
          void createFromPack(item, version?.id).finally(() => setBusy(false));
        }}
      >
        {lead ? 'Create instance' : 'Create'}
      </Button>
    );
  }

  if (!instance) {
    const stagedEntry = stagedItem(item.canonical_id);
    const staged = version ? stagedEntry?.version_id === version.id : stagedEntry !== undefined;
    return (
      <Button
        {...look}
        variant={staged ? 'secondary' : look.variant}
        icon={staged ? 'check' : 'plus'}
        pressed={staged}
        title={
          staged
            ? 'Remove from your picks'
            : version && stagedEntry
              ? `Switch your pick to ${version.version_number}`
              : 'Pick it, then choose where your picks go'
        }
        onClick={() => {
          if (staged) unstage(item.canonical_id);
          else stageContent(item, version);
        }}
      >
        {staged ? 'Picked' : 'Pick'}
      </Button>
    );
  }

  if (item.kind === 'modpack') {
    return (
      <>
        <Button {...look} icon="plus" title={`Choose files for ${instance.name}`} onClick={() => setPicking(true)}>
          Choose files
        </Button>
        {picking && (
          <ModpackPicker
            key={`${instance.id}\n${item.canonical_id}\n${version?.id ?? ''}`}
            instanceId={instance.id}
            canonicalId={item.canonical_id}
            versionId={version?.id}
            onClose={() => setPicking(false)}
          />
        )}
      </>
    );
  }

  const wanted: Runnable = version ? { kind: item.kind, loaders: item.loaders, versions: [version] } : item;
  if (!fits(instance, wanted)) {
    return (
      <Chip
        tone="warn"
        icon="alert"
        title={`${version ? 'This does not run' : 'No version runs'} on ${gameLabel(instance)}`}
      >
        {version ? 'Does not fit' : 'No version fits'}
      </Chip>
    );
  }
  const label = version ? `${item.title} ${version.version_number}` : item.title;
  return (
    <Button
      {...look}
      icon="plus"
      busy={busy}
      disabled={busy}
      title={`Install ${label} into ${instance.name}`}
      onClick={() => {
        setBusy(true);
        void flow
          .add(
            [{ canonical_id: item.canonical_id, kind: item.kind, ...(version ? { version_id: version.id } : {}) }],
            label,
            loaderAlong(instance, wanted),
          )
          .finally(() => setBusy(false));
      }}
    >
      Install{withLoader(instance, wanted)}
    </Button>
  );
}
