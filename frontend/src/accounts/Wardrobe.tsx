import type { JSX } from 'preact';
import { useLayoutEffect, useMemo, useRef } from 'preact/hooks';
import { DEFAULT_SKINS } from './default-skins';
import {
  applySkin,
  cancelPendingApply,
  changeSavedSkinCape,
  deleteSavedSkin,
  doorOf,
  downloadSavedSkin,
  flushPendingApply,
  inferredProfileSavedSkin,
  previewProfileSkin,
  resetProfileCape,
  resetProfileSkin,
  savedDefaultSkin,
  saveProfileSkinLocally,
  selectDefaultSkin,
  selectSavedSkin,
  setWardrobeNotice,
  wardrobeContext,
  wardrobeData,
  wardrobeNotice,
  wardrobeOp,
  wardrobeSelection,
} from './wardrobe-state';
import { profileCape as accountProfileCape } from './player-skin';
import { Notice, Status } from '../ui/Atoms';
import { PageTop } from '../ui/Page';
import { AccountPicker } from './AccountPicker';
import type { ContextMenuItem } from '../ui/ContextMenu';
import {
  boundedMessage,
  capeFileUrl,
  DEFAULT_SKIN_SOURCE,
  lookupCapeFileUrl,
  lookupSkinFileUrl,
  savedSkinFileUrl,
  sortSavedSkins,
  stagedSkinPreviewSrc,
  profileSkinFileUrl,
} from './api';
import { CapePicker } from './CapePicker';
import { SkinDoors, type SkinDoor } from './SkinDoors';
import { SkinEditDialog } from './SkinEditDialog';
import { SkinFinder } from './SkinFinder';
import { savedSkinMenuItems } from './skin-menu';
import { SkinFigure, SkinRoom, type SkinStageModel } from './SkinStage';
import { SkinUploadDialog } from './SkinUploadDialog';
import { NO_CAPE_VALUE } from './types';
import { type SavedSkinRecord } from '../generated/SavedSkinRecord';
import { useSavedSkinEditWorkflow } from './use-saved-skin-edit-workflow';
import { useSavedSkinLookupWorkflow } from './use-saved-skin-lookup-workflow';
import { useSavedSkinNativeDragDrop } from './use-saved-skin-native-drag-drop';
import { useSavedSkinUploadWorkflow } from './use-saved-skin-upload-workflow';

/** With "No cape" under them they fit beside the figure in the smallest window. */
const CAPES_SHOWN = 5;

/**
 * The player's skins and those that come with the game, each behind a door of its own; the one in hand stands open and
 * holds what can be done with it, its capes too. The first door takes a PNG. Another account wears another of the same
 * skins, so on a switch the doors stay and that one opens.
 */
export function Wardrobe({
  offline,
  accountsProblem,
}: {
  offline: boolean;
  accountsProblem: string | null;
}): JSX.Element {
  const bodyRef = useRef<HTMLDivElement>(null);
  const data = wardrobeData.value;
  const selection = wardrobeSelection.value;
  const op = wardrobeOp.value;
  const { skinActionsEnabled: canWear, account } = wardrobeContext.value;

  const lookup = useSavedSkinLookupWorkflow();
  const edit = useSavedSkinEditWorkflow();
  const upload = useSavedSkinUploadWorkflow();

  const skins = data.skins;
  const savedByKey = useMemo(() => new Map(skins.map((skin) => [skin.texture_key, skin])), [skins]);
  const sorted = useMemo(() => sortSavedSkins(skins, 'recent'), [skins]);
  const ownSkins = sorted.filter((skin) => skin.source !== DEFAULT_SKIN_SOURCE);
  const capes = account?.minecraft_profile?.capes ?? [];
  const capeSrc = (capeId: string | null | undefined): string | undefined => {
    const cape = capeId ? capes.find((candidate) => candidate.id === capeId) : undefined;
    return cape ? capeFileUrl(cape) : undefined;
  };

  const pending = data.pendingApply;
  const queuedKey = pending?.phase === 'queued' || pending?.phase === 'applying' ? pending.texture_key : null;
  const profileSkin = account?.profile_skin;
  const profileCape = accountProfileCape(account);
  const profileSavedKey = inferredProfileSavedSkin()?.texture_key ?? null;
  const isWorn = (skin: SavedSkinRecord): boolean =>
    Boolean(skin.applied_at || (canWear && skin.texture_key === profileSavedKey));
  const wornSkin = skins.find(isWorn) ?? null;

  // What is in hand: a looked-up player, a built-in skin, the profile's own skin, or a saved one.
  const inHandDefault = selection.kind === 'default' ? DEFAULT_SKINS.find((skin) => skin.id === selection.id) : null;
  const inHandSaved =
    selection.kind === 'default'
      ? null
      : ((selection.kind === 'saved' ? savedByKey.get(selection.key) : null) ??
        (profileSavedKey ? savedByKey.get(profileSavedKey) : null) ??
        (queuedKey ? savedByKey.get(queuedKey) : null) ??
        skins.find((skin) => Boolean(skin.applied_at)) ??
        sorted[0] ??
        null);
  const lookedUp = selection.kind === 'lookup' && lookup.lookupState === 'ready' ? lookup.lookupProfile : null;
  const onProfile = selection.kind === 'profile' && Boolean(profileSkin);
  const onlyProfile = data.state === 'ready' && skins.length === 0 && Boolean(profileSkin);
  const savedInHand = !lookedUp && !inHandDefault && !onProfile ? inHandSaved : null;
  const savedOfDefault = inHandDefault ? savedDefaultSkin(inHandDefault, skins) : null;
  // A cape belongs to a saved skin; a built-in skin has one once it has a saved copy. Until then the capes
  // show what is worn and cannot be changed.
  const capeSkin = lookedUp || onProfile ? null : (savedInHand ?? savedOfDefault);

  const viewSaved = async (key: string): Promise<void> => {
    if (edit.editKey && edit.editKey !== key && !(await edit.closeSkinEditBeforeChanging())) return;
    selectSavedSkin(key);
  };
  const startEdit = async (skin: SavedSkinRecord): Promise<void> => {
    if (await edit.startEdit(skin)) selectSavedSkin(skin.texture_key);
  };
  const working = op?.kind === 'apply' || op?.kind === 'flush' || op?.kind === 'cancel-pending';
  const menuFor = (skin: SavedSkinRecord): ContextMenuItem[] =>
    op?.kind === 'delete' && op.key === skin.texture_key
      ? []
      : savedSkinMenuItems({
          worn: isWorn(skin),
          queued: queuedKey === skin.texture_key,
          editing: edit.editKey === skin.texture_key,
          offerWear: canWear && savedInHand !== skin,
          busy: working,
          onWear: async () => {
            if (await edit.closeSkinEditBeforeChanging()) await applySkin(skin.texture_key);
          },
          onWearNow: () => void flushPendingApply(),
          onCancelQueue: () => void cancelPendingApply(),
          onEdit: () => void startEdit(skin),
          onDownload: () => void downloadSavedSkin(skin),
          onDelete: () => void deleteSavedSkin(skin),
        });

  const editing = savedInHand !== null && edit.editKey === savedInHand.texture_key;
  const stage: SkinStageModel = lookedUp
    ? { kind: 'lookup', profile: lookedUp, variant: lookup.lookupVariant }
    : inHandDefault
      ? {
          kind: 'default',
          skin: inHandDefault,
          capeSrc: capeSrc(savedOfDefault?.cape_id),
          worn: Boolean(savedOfDefault && isWorn(savedOfDefault)),
        }
      : onProfile || (!savedInHand && onlyProfile)
        ? { kind: 'profile' }
        : savedInHand
          ? {
              kind: 'saved',
              skin: savedInHand,
              capeSrc: capeSrc(savedInHand.cape_id),
              queued: savedInHand.texture_key === queuedKey,
              worn: isWorn(savedInHand),
              edit: editing
                ? {
                    src: edit.editReplacement ? stagedSkinPreviewSrc(edit.editReplacement) : null,
                    variant: edit.editVariant,
                    capeSrc: capeSrc(edit.editCapeId === NO_CAPE_VALUE ? null : edit.editCapeId),
                  }
                : null,
              menuItems: menuFor(savedInHand),
            }
          : data.state === 'ready'
            ? { kind: 'default', skin: DEFAULT_SKINS[0]!, worn: false }
            : { kind: 'loading' };

  useSavedSkinNativeDragDrop({
    dropSurfaceRef: bodyRef,
    editKey: edit.editKey,
    uploadBusy: op !== null,
    editBusy: Boolean(edit.editBusyKey || edit.editDetectBusyKey),
    setUploadDragActive: upload.setUploadDragActive,
    setEditReplacementDragActive: edit.setEditReplacementDragActive,
    notifyError: setWardrobeNotice,
    stageUploadFile: upload.stageUploadFile,
    stageEditReplacementFile: edit.stageEditReplacementFile,
  });

  const profileMenu: ContextMenuItem[] = [];
  if (canWear && profileSkin && op === null) {
    profileMenu.push(
      { icon: 'download', label: 'Save locally', onSelect: () => void saveProfileSkinLocally() },
      { icon: 'x', label: 'Reset skin', onSelect: () => void resetProfileSkin() },
    );
  }
  if (canWear && profileCape && op === null) {
    profileMenu.push({ icon: 'x', label: 'Remove cape', onSelect: () => void resetProfileCape() });
  }

  const problems = [
    accountsProblem,
    wardrobeNotice.value,
    pending?.error ? boundedMessage(pending.error, 'Minecraft profile apply failed.') : null,
  ].filter((text): text is string => Boolean(text));

  const editingSkin = edit.editKey ? (savedByKey.get(edit.editKey) ?? null) : null;
  const savedDoor = (skin: SavedSkinRecord): SkinDoor => ({
    key: doorOf(skin.texture_key),
    name: skin.name,
    worn: isWorn(skin),
    queued: queuedKey === skin.texture_key,
    disabled: op?.kind === 'delete' && op.key === skin.texture_key,
    menuItems: menuFor(skin),
    onOpen: () => void viewSaved(skin.texture_key),
    art: {
      cacheKey: `${skin.texture_key}:${skin.variant}:${capeSrc(skin.cape_id) ? skin.cape_id : ''}`,
      src: savedSkinFileUrl(skin),
      variant: skin.variant,
      capeSrc: capeSrc(skin.cape_id),
      textureIdentity: `saved:${skin.texture_key}`,
      capeIdentity: skin.cape_id ?? undefined,
    },
  });
  const doors = ownSkins.map(savedDoor);
  // The profile's own skin has a door while no saved skin is known to be it.
  if (account && profileSkin && !profileSavedKey) {
    doors.unshift({
      key: `profile:${account.account_id}`,
      name: 'Current skin',
      worn: true,
      menuItems: profileMenu,
      onOpen: previewProfileSkin,
      art: {
        cacheKey: `profile:${account.account_id}:${profileSkin.id}:${profileSkin.url}:${profileSkin.variant}:${profileCape?.id ?? ''}`,
        src: profileSkinFileUrl(),
        variant: profileSkin.variant,
        capeSrc: profileCape ? capeFileUrl(profileCape) : undefined,
        textureIdentity: `profile:${account.account_id}:${profileSkin.id}:${profileSkin.url}`,
        capeIdentity: profileCape?.id,
      },
    });
  }
  if (lookedUp) {
    const src = lookupSkinFileUrl(lookedUp);
    doors.push({
      key: doorOf('lookup'),
      name: lookedUp.username,
      onOpen: () => {},
      art: {
        cacheKey: src,
        src,
        variant: lookup.lookupVariant,
        capeSrc: lookupCapeFileUrl(lookedUp),
        textureIdentity: src,
      },
    });
  }
  for (const skin of DEFAULT_SKINS) {
    const saved = savedDefaultSkin(skin, skins);
    doors.push({
      key: skin.id,
      name: skin.name,
      worn: Boolean(saved && isWorn(saved)),
      queued: Boolean(saved && queuedKey === saved.texture_key),
      onOpen: () => selectDefaultSkin(skin.id),
      art: {
        cacheKey: `default:${skin.id}:${capeSrc(saved?.cape_id) ? saved?.cape_id : ''}`,
        src: skin.src,
        variant: skin.variant,
        capeSrc: capeSrc(saved?.cape_id),
        textureIdentity: skin.src,
        capeIdentity: saved?.cape_id ?? undefined,
      },
    });
  }
  const inHand =
    stage.kind === 'saved'
      ? (DEFAULT_SKINS.find((skin) => savedDefaultSkin(skin, skins) === stage.skin)?.id ??
        doorOf(stage.skin.texture_key))
      : stage.kind === 'default'
        ? stage.skin.id
        : stage.kind === 'profile'
          ? `profile:${account?.account_id}`
          : doorOf(stage.kind);

  // The one worn stands first when the page opens, then the one in hand; what comes later stands in front of them.
  // Nothing else moves.
  const order = useRef<string[]>([]);
  if (data.state === 'ready') {
    const late = doors.filter((door) => !order.current.includes(door.key));
    const rank = (door: SkinDoor): number => (door.worn ? 2 : door.key === inHand ? 1 : 0);
    late.sort((left, right) => rank(right) - rank(left));
    order.current = [...late.map((door) => door.key), ...order.current];
    doors.sort((left, right) => order.current.indexOf(left.key) - order.current.indexOf(right.key));
  }

  // Until the skins are those of the account now played as, and the one in hand is among them, the doors stand as they
  // did. If it was deleted, the door next to its own opens.
  const stood = useRef<{ row: JSX.Element; doors: SkinDoor[]; open: string; selection: typeof selection } | null>(null);
  const missing = selection.kind === 'saved' && !savedByKey.has(selection.key);
  const deleted = data.state === 'ready' && missing && stood.current?.selection === selection && op?.kind !== 'edit';
  useLayoutEffect(() => {
    if (!deleted) return;
    const { doors: before, open } = stood.current!;
    const at = before.findIndex((door) => door.key === open);
    const near = [...before.slice(at), ...before.slice(0, at).reverse()].map((door) => door.key);
    const next = near.map((key) => doors.find((door) => door.key === key)).find(Boolean);
    next?.onOpen();
  }, [deleted]);
  if (data.state === 'ready' && !(missing && stood.current)) {
    const row = (
      <SkinDoors
        doors={doors}
        open={inHand}
        add={{
          disabled: !upload.canUpload,
          dropping: upload.uploadDragActive,
          onAdd: upload.openUploadPicker,
        }}
        figure={(stands) => <SkinFigure model={stage} account={account} stands={stands} />}
        room={
          <SkinRoom
            model={stage}
            account={account}
            canWear={canWear}
            offline={offline}
            capes={
              capes.length > 0 && (
                <CapePicker
                  capes={capes}
                  most={CAPES_SHOWN}
                  value={(capeSkin ?? wornSkin)?.cape_id ?? NO_CAPE_VALUE}
                  busy={op?.kind === 'cape'}
                  locked={capeSkin ? undefined : 'Save or wear this skin to choose its cape'}
                  onChange={(value) =>
                    capeSkin && void changeSavedSkinCape(capeSkin, value === NO_CAPE_VALUE ? null : value)
                  }
                />
              )
            }
            onSaveLookup={(wear) => void lookup.saveUsernameSkin(wear)}
          />
        }
      />
    );
    stood.current = { row, doors, open: inHand, selection };
  }

  return (
    <>
      <input
        ref={edit.editTextureInputRef}
        type="file"
        accept="image/png"
        hidden
        onChange={(event) => {
          const file = event.currentTarget.files?.[0];
          if (file) edit.stageEditReplacementFile(file);
        }}
      />
      <input
        ref={upload.fileInputRef}
        type="file"
        accept="image/png"
        hidden
        onChange={(event) => {
          const file = event.currentTarget.files?.[0];
          if (file) upload.handleUploadInputFile(file);
        }}
      />

      <PageTop
        tools={
          <SkinFinder
            username={lookup.lookupUsername}
            busy={lookup.lookupBusy && lookup.lookupState === 'loading'}
            found={lookedUp !== null}
            problem={lookup.lookupError}
            onUsernameChange={lookup.handleLookupUsernameChange}
            onLookup={() => void lookup.lookupSkin()}
          />
        }
      >
        <AccountPicker />
      </PageTop>

      <div
        ref={bodyRef}
        class="cp-wardrobe"
        onDragEnter={upload.uploadDrop.onDragEnter}
        onDragOver={upload.uploadDrop.onDragOver}
        onDragLeave={upload.uploadDrop.onDragLeave}
        onDrop={upload.uploadDrop.onDrop}
      >
        {problems.map((text) => (
          <Notice key={text} tone="err" role="alert">
            <p>{text}</p>
          </Notice>
        ))}
        {stood.current?.row ?? <Status busy>Loading skins</Status>}
      </div>

      <SkinUploadDialog upload={upload} capes={capes} capeSrc={capeSrc} />
      <SkinEditDialog
        skin={editingSkin}
        edit={edit}
        capes={capes}
        capeSrc={capeSrc}
        deleting={op?.kind === 'delete' && op.key === editingSkin?.texture_key}
      />
    </>
  );
}
