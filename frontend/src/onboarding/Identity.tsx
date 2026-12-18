import type { ComponentChildren, JSX } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { USERNAME_MAX_LEN, USERNAME_MIN_LEN } from '../accounts/player-name';
import { Ring } from '../ui/Atoms';
import { Logo } from '../ui/Logo';
import { Icon } from '../ui/Icons';
import { MicrosoftMark } from '../ui/MicrosoftMark';
import { playCue, playKey } from './feedback';
import { Face, Skins } from './Skins';
import { Back, Next } from './Step';
import type { Identity as IdentityState } from './use-identity';

export function Identity({
  identity,
  onBack,
  saving,
  busy,
  error,
  children,
}: {
  identity: IdentityState;
  onBack: () => void;
  saving: boolean;
  busy: boolean;
  error: string | null;
  children: ComponentChildren;
}): JSX.Element {
  const { view, player, canSignIn, name, nameError, look, match } = identity;
  const waiting = view === 'waiting';
  const offline = view === 'offline';
  const field = useRef<HTMLInputElement>(null);
  const avatar = useRef<HTMLButtonElement>(null);
  const [showHint, setShowHint] = useState(false);
  const [choosing, setChoosing] = useState(false);
  const message = error ?? identity.signInError ?? identity.signInUnavailable;
  const ready = !!identity.choice;
  const open = choosing && offline && ready;
  useLayoutEffect(() => {
    if (!offline) setChoosing(false);
  }, [offline]);

  return (
    <>
      <div class="cp-ob-pane" inert={open} data-waiting={waiting}>
        <div class="cp-ob-slot" data-ready={ready}>
          <Logo size={88} />
          {ready && (
            <button
              type="button"
              class="cp-ob-player"
              ref={avatar}
              aria-label={offline ? 'Change skin' : player.name}
              aria-describedby={offline ? 'cp-current-skin' : undefined}
              title={offline ? 'Change skin' : undefined}
              disabled={!offline}
              data-sound-silent="true"
              onClick={() => {
                playCue('tap');
                setChoosing(true);
              }}
            >
              <Face identity={identity} />
              {offline && (
                <span class="cp-ob-edit">
                  <Icon name="shirt" size={16} />
                </span>
              )}
            </button>
          )}
        </div>
        <h1>{waiting ? 'Signing in' : offline ? 'Who’s playing?' : <span class="cp-ob-name">{player.name}</span>}</h1>
        {offline ? (
          <div class="cp-ob-body">
            {canSignIn && (
              <button
                type="button"
                class={`cp-btn cp-btn--lg cp-ob-msa cp-btn--${name ? 'soft' : 'primary'}`}
                onClick={() => void identity.signIn()}
              >
                <span class="cp-ob-msa-mark">
                  <MicrosoftMark />
                </span>
                Sign in with Microsoft
              </button>
            )}
            <label class="cp-ob-prompt" for="cp-player-name">
              {canSignIn ? 'or play offline' : 'Play offline'}
            </label>
            <div
              class="cp-field cp-field--lead cp-ob-field"
              data-long={name.length > 11}
              aria-invalid={!!nameError || undefined}
            >
              {saving ? (
                <span class="cp-ob-name">{name.trim()}</span>
              ) : (
                <input
                  ref={field}
                  id="cp-player-name"
                  aria-label="Player name"
                  placeholder="Enter your player name"
                  aria-describedby="cp-name-help"
                  autoComplete="off"
                  spellcheck={false}
                  maxLength={USERNAME_MAX_LEN}
                  value={name}
                  onFocus={() => setShowHint(false)}
                  onBlur={() => setShowHint(true)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.isComposing) setShowHint(true);
                  }}
                  onInput={(e) => {
                    const next = e.currentTarget.value;
                    if (next !== name && !e.isComposing) playKey(next.length < name.length);
                    identity.setName(next);
                  }}
                  aria-invalid={!!nameError || undefined}
                />
              )}
              {ready && (
                <button type="submit" class="cp-btn cp-btn--primary" aria-label="Open Axial" disabled={busy}>
                  <span>{busy ? 'Starting…' : 'Open Axial'}</span>
                  {busy ? <Ring /> : <Icon name="arrow-right" size={16} />}
                </button>
              )}
            </div>
            <div class="cp-ob-help" id="cp-name-help" role="status">
              {nameError ? (
                <span class="cp-ob-error" role="alert">
                  {nameError}
                </span>
              ) : showHint && name && name.length < USERNAME_MIN_LEN ? (
                `At least ${USERNAME_MIN_LEN} characters`
              ) : null}
              {ready && (
                <span class="cp-ob-a11y" id="cp-current-skin">
                  {look === match ? 'Minecraft skin matched' : 'Current skin'} {look.name}
                </span>
              )}
            </div>
          </div>
        ) : (
          <div class="cp-ob-body">
            <p class="cp-ob-lead" role="status">
              {waiting ? 'Close the Microsoft window to cancel.' : 'Signed in with Microsoft'}
            </p>
            {waiting && <Ring size={24} />}
            {!waiting && (!saving || busy) && (
              <Next label={busy ? 'Starting…' : 'Open Axial'} disabled={busy || !ready} busy={busy} />
            )}
            {!waiting && !saving && canSignIn && (
              <button class="cp-btn cp-btn--ghost" type="button" onClick={() => void identity.signIn()}>
                Switch account
              </button>
            )}
          </div>
        )}
        {message && (
          <p class="cp-ob-error" role="alert">
            {message}
          </p>
        )}
      </div>
      {offline && ready && (
        <Skins
          identity={identity}
          open={open}
          avatar={avatar}
          onClose={(picked) => {
            setChoosing(false);
            queueMicrotask(() => (picked ? field.current : avatar.current)?.focus({ preventScroll: true }));
          }}
        />
      )}
      {!open && children}
      {!waiting && !open && <Back onClick={onBack} />}
    </>
  );
}
