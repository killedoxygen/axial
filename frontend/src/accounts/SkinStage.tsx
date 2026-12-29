import type { ComponentChildren, JSX } from 'preact';
import { signal } from '@preact/signals';
import { useEffect, useRef, useState } from 'preact/hooks';
import type { DefaultSkin } from './default-skins';
import {
  applyDefaultSkin,
  applySkin,
  flushPendingApply,
  resetProfileCape,
  resetProfileSkin,
  saveProfileSkinLocally,
  wardrobeOp,
} from './wardrobe-state';
import { profileCape, profileSkinTextureSrc } from './player-skin';
import { Button, IconButton, Status } from '../ui/Atoms';
import { openContextMenu, type ContextMenuItem } from '../ui/ContextMenu';
import { capeFileUrl, lookupCapeFileUrl, lookupSkinFileUrl, savedSkinFileUrl } from './api';
import { LazySkinThreePreview } from './LazySkinThreePreview';
import type { AccountView } from '../generated/AccountView';
import type { UsernameProfile } from '../generated/UsernameProfile';
import type { SavedSkinRecord } from '../generated/SavedSkinRecord';
import type { SkinVariant } from '../generated/SkinVariant';

/** The figure fills its scene from head to feet; the scene is let out by these shares to make room for it. */
const FIT = { top: 0.15, bottom: 0.14, side: 0.08 };

export type SkinStageModel =
  | { kind: 'loading' }
  | { kind: 'lookup'; profile: UsernameProfile; variant: SkinVariant }
  | { kind: 'default'; skin: DefaultSkin; capeSrc?: string; worn: boolean }
  | { kind: 'profile' }
  | {
      kind: 'saved';
      skin: SavedSkinRecord;
      capeSrc?: string;
      queued: boolean;
      worn: boolean;
      /** While it is being edited the stage shows the edit, not the saved skin. */
      edit: { src: string | null; variant: SkinVariant; capeSrc?: string } | null;
      menuItems: ContextMenuItem[];
    };

interface Figure {
  name: string;
  src: string;
  variant: SkinVariant;
  capeSrc?: string;
}

/** Which way it is over the capes, if at all: the figure shows its back while one is being chosen. */
const capesInHand = signal({ pointer: false, focus: false });

function figureOf(model: SkinStageModel, account: AccountView | null): Figure | null {
  switch (model.kind) {
    case 'lookup':
      return {
        name: model.profile.username,
        src: lookupSkinFileUrl(model.profile),
        variant: model.variant,
        capeSrc: lookupCapeFileUrl(model.profile),
      };
    case 'default':
      return {
        name: model.skin.name,
        src: model.skin.src,
        variant: model.skin.variant,
        capeSrc: model.capeSrc,
      };
    case 'profile': {
      const skin = account?.profile_skin;
      const src = account && profileSkinTextureSrc(account);
      const cape = profileCape(account);
      if (!skin || !src) return null;
      return {
        name: account.display_name,
        src,
        variant: skin.variant,
        capeSrc: cape ? capeFileUrl(cape) : undefined,
      };
    }
    case 'saved':
      return {
        name: model.skin.name,
        src: model.edit?.src ?? savedSkinFileUrl(model.skin),
        variant: model.edit?.variant ?? model.skin.variant,
        capeSrc: model.edit ? model.edit.capeSrc : model.capeSrc,
      };
    case 'loading':
      return null;
  }
}

/**
 * The live figure behind the open door. When that closes, it comes to rest as its picture stands, which then takes its
 * place; the next door's picture gives its place up once the live figure wears the same skin.
 */
export function SkinFigure({
  model,
  account,
  stands,
}: {
  model: SkinStageModel;
  account: AccountView | null;
  /** The open door is the one it stands behind. */
  stands: boolean;
}): JSX.Element | null {
  const wanted = stands ? figureOf(model, account) : null;
  const last = useRef(wanted);
  if (wanted) last.current = wanted;
  const [worn, setWorn] = useState('');
  const { pointer, focus } = capesInHand.value;
  const figure = last.current;
  if (!figure) return null;
  const live = worn === figure.src;
  return (
    <div class="cp-stage-figure" data-live={live || undefined}>
      <LazySkinThreePreview
        {...figure}
        showOuterLayers
        fitPadding={FIT}
        turned={stands && (pointer || focus)}
        resting={!stands || !live}
        onWorn={setWorn}
      />
    </div>
  );
}

/** What can be done with the skin behind the open door, and its capes. */
export function SkinRoom({
  model,
  account,
  canWear,
  offline,
  capes,
  onSaveLookup,
}: {
  model: SkinStageModel;
  /** Who would wear it. */
  account: AccountView | null;
  canWear: boolean;
  offline: boolean;
  capes: ComponentChildren;
  onSaveLookup: (wear: boolean) => void;
}): JSX.Element {
  const op = wardrobeOp.value;
  const busy = op !== null;

  const wear = (run: () => void, working: boolean): JSX.Element | false =>
    canWear && (
      <Button size="lg" icon="shirt" busy={working} disabled={busy} sound="affirm" onClick={run}>
        Wear this skin
      </Button>
    );
  const inAxial = <p>Only Axial shows it. Minecraft picks its own skin for offline players.</p>;
  const more = (items: ContextMenuItem[]): JSX.Element | false =>
    items.length > 0 && (
      <IconButton icon="dots" tooltip="More actions" onClick={(event) => openContextMenu(event, items)} />
    );

  const state = (): ComponentChildren => {
    switch (model.kind) {
      case 'lookup': {
        const saving = op?.kind === 'lookup';
        return (
          <>
            {canWear && (
              <Button
                size="lg"
                icon="shirt"
                busy={saving}
                disabled={busy}
                sound="affirm"
                onClick={() => onSaveLookup(true)}
              >
                Save and wear
              </Button>
            )}
            <Button
              size="lg"
              variant={canWear ? 'secondary' : 'primary'}
              icon={canWear ? undefined : 'download'}
              busy={!canWear && saving}
              disabled={busy}
              title="Keep a copy in your skins"
              onClick={() => onSaveLookup(false)}
            >
              Save
            </Button>
          </>
        );
      }
      case 'default':
        return model.worn ? (
          <Status tone="ok">Wearing</Status>
        ) : offline ? (
          inAxial
        ) : (
          wear(() => void applyDefaultSkin(model.skin), op?.kind === 'apply' || op?.kind === 'upload')
        );
      case 'profile': {
        const menu: ContextMenuItem[] = [];
        if (canWear) menu.push({ icon: 'x', label: 'Reset profile skin', onSelect: () => void resetProfileSkin() });
        if (canWear && profileCape(account)) {
          menu.push({ icon: 'x', label: 'Reset profile cape', onSelect: () => void resetProfileCape() });
        }
        return (
          <>
            <Status tone="ok">Wearing</Status>
            {canWear && (
              <Button
                size="lg"
                variant="secondary"
                icon="download"
                busy={op?.kind === 'save-profile'}
                disabled={busy}
                title="Keep a copy of this skin in your skins"
                onClick={() => void saveProfileSkinLocally()}
              >
                Save
              </Button>
            )}
            {more(menu)}
          </>
        );
      }
      case 'saved': {
        if (model.edit) return null;
        const key = model.skin.texture_key;
        return (
          <>
            {model.queued ? (
              <Button
                size="lg"
                icon="check"
                busy={op?.kind === 'flush'}
                disabled={!canWear || busy}
                sound="affirm"
                onClick={() => void flushPendingApply()}
              >
                Wear now
              </Button>
            ) : model.worn ? (
              <Status tone="ok">Wearing</Status>
            ) : offline ? (
              inAxial
            ) : (
              wear(() => void applySkin(key), op?.kind === 'apply' && op.key === key)
            )}
            {more(model.menuItems)}
          </>
        );
      }
      case 'loading':
        return null;
    }
  };

  useEffect(
    () => () => {
      capesInHand.value = { pointer: false, focus: false };
    },
    [],
  );
  const hold = (now: Partial<typeof capesInHand.value>): void => {
    capesInHand.value = { ...capesInHand.value, ...now };
  };
  return (
    <>
      <div class="cp-stage-state">{state()}</div>
      {capes && (
        <div
          class="cp-stage-capes"
          onPointerEnter={() => hold({ pointer: true })}
          onPointerLeave={() => hold({ pointer: false })}
          onFocusIn={(event) => hold({ focus: (event.target as HTMLElement).matches(':focus-visible') })}
          onFocusOut={() => hold({ focus: false })}
        >
          {capes}
        </div>
      )}
    </>
  );
}
