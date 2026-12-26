import { computed, signal } from '@preact/signals';
import { DEFAULT_SKINS, type DefaultSkin } from './default-skins';
import {
  FALLBACK_SKIN_ACCOUNT_KEY,
  hasSelectedSkinForAccount,
  launcherSkinAccountKey,
  resetSelectedSkin,
  selectedSkinForAccount,
  setSelectedSkin,
} from './player-skin';
import { toast } from '../app/toast';
import { showConfirm } from '../ui/Dialog';
import {
  applySavedSkinCommand,
  cancelPendingSkin,
  DEFAULT_SKIN_SOURCE,
  defaultSkinFile,
  deleteSavedSkinRecord,
  downloadBlob,
  fetchSavedSkinPng,
  flushPendingSkin,
  resetProfileCapeCommand,
  resetProfileSkinCommand,
  saveProfileSkin,
  savedSkinApplyErrorMessage,
  savedSkinDownloadFilename,
  skinActionErrorMessage,
  updateSavedSkin,
  uploadSavedSkin,
} from './api';
import type { AccountView } from '../generated/AccountView';
import type { PendingSkinStatus } from '../generated/PendingSkinStatus';
import type { SavedSkinRecord } from '../generated/SavedSkinRecord';
import type { SavedSkinsResponse } from '../generated/SavedSkinsResponse';
import type { SkinVariant } from '../generated/SkinVariant';
import { saveNativeSkinPng } from '../platform/native';
import { refreshAccountsData } from './state';

export type WardrobeSelection =
  | { kind: 'saved'; key: string }
  | { kind: 'default'; id: string }
  | { kind: 'profile' }
  | { kind: 'lookup' }
  | { kind: 'none' };

export interface WardrobeContext {
  accountKey: string;
  selectionRevision: number | null;
  skinActionsEnabled: boolean;
  /** The selected Microsoft account, whose Minecraft profile the wardrobe changes. */
  account: AccountView | null;
}

export interface WardrobeCapture {
  context: WardrobeContext;
  revision: number;
}

export interface WardrobeData {
  state: 'loading' | 'ready';
  skins: SavedSkinRecord[];
  pendingApply: PendingSkinStatus | null;
}

export type WardrobeOpKind =
  | 'apply'
  | 'flush'
  | 'cancel-pending'
  | 'delete'
  | 'download'
  | 'upload'
  | 'save-profile'
  | 'reset-profile-skin'
  | 'reset-profile-cape'
  | 'cape'
  | 'lookup'
  | 'edit';

export interface WardrobeOp {
  kind: WardrobeOpKind;
  key?: string;
}

export const wardrobeContext = signal<WardrobeContext>({
  accountKey: 'account:fallback',
  selectionRevision: null,
  skinActionsEnabled: false,
  account: null,
});
// The page sets the context again whenever the saved skins are other ones, so these follow only its account.
const wardrobeAccountKey = computed(() => wardrobeContext.value.accountKey);
const savedSkins = signal<SavedSkinsResponse | null>(null);
/** The saved skins as the account in the wardrobe wears them. */
export const wardrobeData = computed<WardrobeData>(() => {
  if (!savedSkins.value) return { state: 'loading', skins: [], pendingApply: null };
  const { account_id, skins, pending } = savedSkins.value;
  const key = account_id === null ? FALLBACK_SKIN_ACCOUNT_KEY : launcherSkinAccountKey(account_id);
  if (key !== wardrobeAccountKey.value) return { state: 'loading', skins, pendingApply: null };
  return { state: 'ready', skins, pendingApply: pending };
});
export const wardrobeSelection = signal<WardrobeSelection>({ kind: 'none' });
export const wardrobeOp = signal<WardrobeOp | null>(null);
export const wardrobeNotice = signal<string | null>(null);

let wardrobeContextRevision = 0;
let profileSeedRequestId = 0;
let profileSeedKey: string | null = null;
const profileSavedKey = signal<string | null>(null);

export function receiveSkins(next: SavedSkinsResponse): void {
  const applying = isPendingActive(savedSkins.value?.pending ?? null);
  savedSkins.value = next;
  // Minecraft's profile is another one after that.
  if (applying && !isPendingActive(next.pending)) void refreshAccountsData();
}

export function setWardrobeNotice(text: string | null): void {
  wardrobeNotice.value = text;
}

export function wardrobeBusy(): boolean {
  return wardrobeOp.value !== null;
}

export function captureWardrobeContext(): WardrobeCapture {
  return { context: wardrobeContext.value, revision: wardrobeContextRevision };
}

export function isWardrobeContextCurrent(capture: WardrobeCapture): boolean {
  return capture.revision === wardrobeContextRevision;
}

function requireCurrentWardrobeContext(capture: WardrobeCapture): void {
  if (!isWardrobeContextCurrent(capture))
    throw new Error('The account changed. Select the skin again before applying it.');
}

function skinCommandQuery(capture: WardrobeCapture, generation?: number): URLSearchParams {
  requireCurrentWardrobeContext(capture);
  const { accountKey, selectionRevision } = capture.context;
  if (selectionRevision === null || accountKey === FALLBACK_SKIN_ACCOUNT_KEY || !accountKey.startsWith('account:')) {
    throw new Error('Refresh the selected account before changing its skin.');
  }
  const query = new URLSearchParams({
    expected_account_id: accountKey.slice('account:'.length),
    expected_selection_revision: String(selectionRevision),
  });
  if (generation !== undefined) query.set('expected_generation', String(generation));
  return query;
}

function pendingSkinCommandQuery(capture: WardrobeCapture): URLSearchParams {
  const pending = wardrobeData.value.pendingApply;
  if (!isPendingActive(pending) || launcherSkinAccountKey(pending.account_id) !== capture.context.accountKey) {
    throw new Error('Refresh the queued skin change before trying again.');
  }
  return skinCommandQuery(capture, pending.generation);
}

function profileSkinKey(account: AccountView | null): string | null {
  const skin = account?.profile_skin;
  return skin ? JSON.stringify([account.account_id, skin.id, skin.url, skin.variant]) : null;
}

function isPendingActive(pending: PendingSkinStatus | null): pending is PendingSkinStatus {
  return pending?.phase === 'queued' || pending?.phase === 'applying';
}

/** The saved copy of a built-in skin, which keeps the name and source it was saved with. */
export function savedDefaultSkin(skin: DefaultSkin, skins = wardrobeData.value.skins): SavedSkinRecord | null {
  return (
    skins.find(
      (saved) => saved.source === DEFAULT_SKIN_SOURCE && saved.name === skin.name && saved.variant === skin.variant,
    ) ?? null
  );
}

/** Called whenever the account or its saved skins are other ones. */
export function setWardrobeContext(next: WardrobeContext): void {
  const current = wardrobeContext.value;
  const accountChanged = current.accountKey !== next.accountKey || current.selectionRevision !== next.selectionRevision;
  if (
    accountChanged ||
    current.skinActionsEnabled !== next.skinActionsEnabled ||
    profileSkinKey(current.account) !== profileSkinKey(next.account)
  ) {
    wardrobeContextRevision += 1;
  }
  wardrobeContext.value = next;
  if (accountChanged) {
    wardrobeSelection.value = { kind: 'none' };
    wardrobeNotice.value = null;
  }
  reconcileWardrobeSelection();
  seedProfileSkin();
}

function currentProfileSeedCandidate(): { key: string; accountKey: string } | null {
  const { accountKey, skinActionsEnabled, account } = wardrobeContext.value;
  const key = profileSkinKey(account);
  if (wardrobeData.value.state !== 'ready' || !skinActionsEnabled || !key) return null;
  return { key, accountKey };
}

function invalidateProfileSeed(): void {
  if (profileSeedKey !== null) profileSeedRequestId += 1;
  profileSeedKey = null;
  profileSavedKey.value = null;
}

export function reconcileWardrobeSelection(): void {
  const { accountKey, skinActionsEnabled, account } = wardrobeContext.value;
  const data = wardrobeData.value;
  const current = wardrobeSelection.value;
  const profileSkin = account?.profile_skin;

  if (current.kind === 'lookup') return;
  if (current.kind === 'profile' && profileSkin) return;

  const preference = selectedSkinForAccount(accountKey);
  if (skinActionsEnabled && profileSkin && !hasSelectedSkinForAccount(accountKey)) {
    wardrobeSelection.value = { kind: 'profile' };
    return;
  }
  if (preference.startsWith('default:')) {
    const id = preference.slice('default:'.length);
    if (DEFAULT_SKINS.some((skin) => skin.id === id)) {
      wardrobeSelection.value = { kind: 'default', id };
      return;
    }
  }
  if (data.state !== 'ready') return;
  if (data.skins.length === 0) {
    if (!preference.startsWith('default:')) resetSelectedSkin(accountKey);
    wardrobeSelection.value = profileSkin ? { kind: 'profile' } : { kind: 'default', id: 'steve' };
    return;
  }
  if (current.kind === 'saved' && data.skins.some((skin) => skin.texture_key === current.key)) return;
  const preferredKey = preference.startsWith('saved:') ? preference.slice('saved:'.length) : null;
  const next =
    (preferredKey ? data.skins.find((skin) => skin.texture_key === preferredKey) : undefined) ??
    data.skins.find((skin) => Boolean(skin.applied_at)) ??
    data.skins[0];
  wardrobeSelection.value = { kind: 'saved', key: next.texture_key };
  if (preferredKey !== next.texture_key) setSelectedSkin(`saved:${next.texture_key}`, accountKey);
}

export function selectSavedSkin(textureKey: string): void {
  wardrobeNotice.value = null;
  wardrobeSelection.value = { kind: 'saved', key: textureKey };
  setSelectedSkin(`saved:${textureKey}`, wardrobeContext.value.accountKey);
}

export function selectDefaultSkin(id: string): void {
  wardrobeNotice.value = null;
  wardrobeSelection.value = { kind: 'default', id };
  setSelectedSkin(`default:${id}`, wardrobeContext.value.accountKey);
}

export function previewProfileSkin(): void {
  wardrobeNotice.value = null;
  wardrobeSelection.value = { kind: 'profile' };
}

export function previewLookupSkin(): void {
  wardrobeNotice.value = null;
  wardrobeSelection.value = { kind: 'lookup' };
}

export function endLookupPreview(): void {
  if (wardrobeSelection.value.kind !== 'lookup') return;
  wardrobeSelection.value = { kind: 'none' };
  reconcileWardrobeSelection();
}

export function returnFromProfilePreview(): void {
  if (wardrobeSelection.value.kind !== 'profile') return;
  wardrobeSelection.value = { kind: 'none' };
  reconcileWardrobeSelection();
}

export function resetWardrobePreview(): void {
  wardrobeNotice.value = null;
  resetSelectedSkin(wardrobeContext.value.accountKey);
  wardrobeSelection.value = { kind: 'default', id: 'steve' };
}

export async function runWardrobeOp<T>(op: WardrobeOp, task: () => Promise<T>): Promise<T | undefined> {
  if (wardrobeOp.value) return undefined;
  wardrobeOp.value = op;
  try {
    return await task();
  } finally {
    wardrobeOp.value = null;
  }
}

async function wardrobeAction(
  op: WardrobeOp,
  fallbackError: string,
  task: () => Promise<string | null | void>,
): Promise<boolean> {
  if (wardrobeOp.value) return false;
  wardrobeOp.value = op;
  wardrobeNotice.value = null;
  const capture = captureWardrobeContext();
  try {
    const summary = await task();
    if (summary && isWardrobeContextCurrent(capture)) toast(summary);
    return true;
  } catch (err: unknown) {
    if (isWardrobeContextCurrent(capture)) wardrobeNotice.value = skinActionErrorMessage(err, fallbackError);
    return false;
  } finally {
    wardrobeOp.value = null;
  }
}

export async function applySavedSkin(
  textureKey: string,
  options: { select?: boolean; capture?: WardrobeCapture } = {},
): Promise<void> {
  const capture = options.capture ?? captureWardrobeContext();
  requireCurrentWardrobeContext(capture);
  if (!capture.context.skinActionsEnabled) throw new Error('Online Minecraft account required.');
  const query = skinCommandQuery(capture);
  query.set('defer', 'true');
  const response = await applySavedSkinCommand(textureKey, query);
  requireCurrentWardrobeContext(capture);
  if (options.select !== false) selectSavedSkin(textureKey);
  toast(response.view_model.summary, 'info');
}

export async function applySkin(textureKey: string): Promise<void> {
  const skin = wardrobeData.value.skins.find((saved) => saved.texture_key === textureKey);
  if (skin?.applied_at) return;
  await wardrobeAction({ kind: 'apply', key: textureKey }, 'Could not apply skin.', () => applySavedSkin(textureKey));
}

export async function flushPendingApply(): Promise<void> {
  const capture = captureWardrobeContext();
  await wardrobeAction({ kind: 'flush' }, 'Could not apply queued skin.', async () => {
    const response = await flushPendingSkin(pendingSkinCommandQuery(capture));
    return response.view_model.summary;
  });
}

export async function cancelPendingApply(): Promise<void> {
  const capture = captureWardrobeContext();
  await wardrobeAction({ kind: 'cancel-pending' }, 'Could not cancel queued skin apply.', async () => {
    const response = await cancelPendingSkin(pendingSkinCommandQuery(capture));
    return response.view_model.summary;
  });
}

export async function deleteSavedSkin(skin: SavedSkinRecord): Promise<void> {
  const capture = captureWardrobeContext();
  const name = skin.name.trim();
  const ok = await showConfirm(
    name
      ? `Delete saved skin "${name}"? This removes it from local saved skins only.`
      : 'Delete this saved skin? This removes it from local saved skins only.',
    { title: 'Delete saved skin', destructive: true, confirmText: 'Delete' },
  );
  if (!ok) return;
  await wardrobeAction({ kind: 'delete', key: skin.texture_key }, 'Could not delete skin.', async () => {
    await deleteSavedSkinRecord(skin.texture_key);
    if (!isWardrobeContextCurrent(capture)) return null;
    const accountKey = capture.context.accountKey;
    if (selectedSkinForAccount(accountKey) === `saved:${skin.texture_key}`) resetSelectedSkin(accountKey);
    if (wardrobeSelection.value.kind === 'saved' && wardrobeSelection.value.key === skin.texture_key) {
      wardrobeSelection.value = { kind: 'none' };
    }
    return name ? `Deleted "${name}"` : 'Skin deleted';
  });
}

export async function downloadSavedSkin(skin: SavedSkinRecord): Promise<void> {
  await wardrobeAction({ kind: 'download', key: skin.texture_key }, 'Could not download skin PNG.', async () => {
    const png = await fetchSavedSkinPng(skin);
    const name = savedSkinDownloadFilename(skin);
    const saved = await saveNativeSkinPng(png, name);
    if (saved === false) return null;
    if (saved === undefined) downloadBlob(png, name);
    return 'Skin PNG downloaded';
  });
}

export async function uploadSkinPng(
  file: File,
  options: {
    name: string;
    /** Left out, the backend picks the model the texture suggests. */
    variant?: SkinVariant;
    capeId?: string | null;
    source?: string;
    applyAfterSave: boolean;
    select?: boolean;
    capture?: WardrobeCapture;
  },
): Promise<SavedSkinRecord | null> {
  const capture = options.capture ?? captureWardrobeContext();
  const params = new URLSearchParams({ name: options.name });
  if (options.variant) params.set('variant', options.variant);
  if (options.capeId) params.set('cape_id', options.capeId);
  if (options.source) params.set('source', options.source);
  const saved = await uploadSavedSkin(file, params);
  if (!isWardrobeContextCurrent(capture)) return saved;
  if (options.select !== false) selectSavedSkin(saved.texture_key);
  if (options.applyAfterSave) {
    try {
      await applySavedSkin(saved.texture_key, { select: options.select !== false, capture });
    } catch (err: unknown) {
      if (isWardrobeContextCurrent(capture)) wardrobeNotice.value = savedSkinApplyErrorMessage(err);
    }
  } else if (options.source !== DEFAULT_SKIN_SOURCE) {
    toast('Skin added to your library');
  }
  return saved;
}

export async function saveProfileSkinLocally(): Promise<void> {
  const capture = captureWardrobeContext();
  if (!wardrobeContext.value.skinActionsEnabled) return;
  await wardrobeAction({ kind: 'save-profile' }, 'Could not save Minecraft profile skin.', async () => {
    const query = skinCommandQuery(capture);
    const saved = await saveProfileSkin(query);
    if (!isWardrobeContextCurrent(capture)) return null;
    profileSavedKey.value = saved.texture_key;
    selectSavedSkin(saved.texture_key);
    return 'Profile skin added to your library';
  });
}

export async function resetProfileSkin(): Promise<void> {
  const capture = captureWardrobeContext();
  const { skinActionsEnabled, account } = wardrobeContext.value;
  if (!skinActionsEnabled || !account?.profile_skin) return;
  const ok = await showConfirm(
    'Reset the active Minecraft profile skin to the default skin? Axial will save the current profile skin locally first.',
    { title: 'Reset profile skin', destructive: true, confirmText: 'Reset' },
  );
  if (!ok) return;
  await wardrobeAction({ kind: 'reset-profile-skin' }, 'Could not reset Minecraft profile skin.', async () => {
    const query = skinCommandQuery(capture);
    const response = await resetProfileSkinCommand(query);
    void refreshAccountsData();
    return response.view_model.summary;
  });
}

export async function resetProfileCape(): Promise<void> {
  const capture = captureWardrobeContext();
  if (!wardrobeContext.value.skinActionsEnabled) return;
  const ok = await showConfirm(
    'Remove the active Minecraft profile cape? Axial will save the current skin and cape pairing locally first.',
    { title: 'Reset profile cape', destructive: true, confirmText: 'Reset cape' },
  );
  if (!ok) return;
  await wardrobeAction({ kind: 'reset-profile-cape' }, 'Could not reset Minecraft profile cape.', async () => {
    const query = skinCommandQuery(capture);
    const response = await resetProfileCapeCommand(query);
    void refreshAccountsData();
    return response.view_model.summary;
  });
}

export async function changeSavedSkinCape(skin: SavedSkinRecord, capeId: string | null): Promise<void> {
  const capture = captureWardrobeContext();
  if ((skin.cape_id ?? null) === capeId) return;
  await wardrobeAction({ kind: 'cape', key: skin.texture_key }, 'Could not update the cape.', async () => {
    const updated = await updateSavedSkin(skin.texture_key, {
      name: skin.name,
      variant: skin.variant,
      cape_id: capeId,
    });
    if (!isWardrobeContextCurrent(capture)) return null;
    if (wardrobeSelection.value.kind !== 'saved') wardrobeSelection.value = { kind: 'saved', key: updated.texture_key };
    if (skin.applied_at && wardrobeContext.value.skinActionsEnabled) {
      return await applySavedSkin(updated.texture_key, { capture });
    }
    return 'Cape updated';
  });
}

export async function applyDefaultSkin(skin: DefaultSkin): Promise<void> {
  if (wardrobeBusy()) return;
  const capture = captureWardrobeContext();
  selectDefaultSkin(skin.id);
  await wardrobeAction({ kind: 'apply', key: skin.id }, 'Could not apply skin.', async () => {
    const existing = savedDefaultSkin(skin);
    if (existing) return await applySavedSkin(existing.texture_key, { select: false, capture });
    await uploadSkinPng(await defaultSkinFile(skin), {
      name: skin.name,
      variant: skin.variant,
      source: DEFAULT_SKIN_SOURCE,
      applyAfterSave: true,
      select: false,
      capture,
    });
    return null;
  });
  if (isWardrobeContextCurrent(capture)) selectDefaultSkin(skin.id);
}

export function seedProfileSkin(): void {
  const seed = currentProfileSeedCandidate();
  if (!seed) {
    invalidateProfileSeed();
    return;
  }
  if (profileSeedKey === seed.key) return;
  const requestId = ++profileSeedRequestId;
  profileSeedKey = seed.key;
  profileSavedKey.value = null;

  const capture = captureWardrobeContext();
  void (async () => saveProfileSkin(skinCommandQuery(capture)))()
    .then((saved) => {
      if (
        profileSeedRequestId !== requestId ||
        profileSeedKey !== seed.key ||
        currentProfileSeedCandidate()?.key !== seed.key
      ) {
        return;
      }
      profileSavedKey.value = saved.texture_key;
      if (!hasSelectedSkinForAccount(seed.accountKey)) {
        wardrobeSelection.value = { kind: 'saved', key: saved.texture_key };
        setSelectedSkin(`saved:${saved.texture_key}`, seed.accountKey);
      }
    })
    .catch(() => {
      if (profileSeedRequestId === requestId && profileSeedKey === seed.key) profileSeedKey = null;
    });
}

export function inferredProfileSavedSkin(): SavedSkinRecord | null {
  if (!currentProfileSeedCandidate() || !profileSavedKey.value) return null;
  return wardrobeData.value.skins.find((skin) => skin.texture_key === profileSavedKey.value) ?? null;
}
