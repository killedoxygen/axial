import type { ComponentChildren, JSX } from 'preact';
import { useState } from 'preact/hooks';
import { USERNAME_MAX_LEN, USERNAME_MIN_LEN } from '../accounts/player-name';
import { Ring } from '../ui/Atoms';
import { Logo } from '../ui/Logo';
import { Icon } from '../ui/Icons';
import { MicrosoftMark } from '../ui/MicrosoftMark';
import { playCue, playKey } from './feedback';
import { Face } from './Face';
import { Back, Next } from './Step';
import type { Identity as IdentityState } from './use-identity';

export function Identity({
  identity,
  onBack,
  children,
}: {
  identity: IdentityState;
  onBack: () => void;
  children: ComponentChildren;
}): JSX.Element {
  const { view, player, canSignIn, name, nameError, look, match } = identity;
  const waiting = view === 'waiting';
  const offline = view === 'offline';
  const [showHint, setShowHint] = useState(false);
  const message = identity.signInError ?? identity.signInUnavailable;
  const ready = !!identity.choice;
  const looks = match ? [match, ...identity.looks] : identity.looks;
  const flip = (by: number): void => {
    playCue('skin');
    identity.setLook(looks[(looks.indexOf(look) + by + looks.length) % looks.length].id);
  };

  return (
    <>
      <div class="cp-ob-pane" data-waiting={waiting}>
        <div class="cp-ob-slot" data-ready={ready}>
          <Logo size={88} />
          {ready && (
            <div class="cp-ob-player">
              <Face identity={identity} />
            </div>
          )}
          {ready &&
            offline &&
            (['Previous', 'Next'] as const).map((to) => (
              <button
                key={to}
                type="button"
                class="cp-ibtn cp-ob-flip"
                data-to={to}
                aria-label={`${to} skin`}
                data-sound-silent="true"
                onClick={() => flip(to === 'Next' ? 1 : -1)}
              >
                <Icon name={to === 'Next' ? 'chevron-right' : 'chevron-left'} size={20} />
              </button>
            ))}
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
              <input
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
              {ready && (
                <button type="submit" class="cp-btn cp-btn--primary" aria-label="Continue">
                  <span>Continue</span>
                  <Icon name="arrow-right" size={16} />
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
                <>
                  <span key={look.id} class="cp-ob-look-name">
                    {look === match ? `Found ${look.name}` : look.name}
                  </span>
                  <span class="cp-ob-look-note">Shown in Axial only. Offline, Minecraft picks its own skin.</span>
                </>
              )}
            </div>
          </div>
        ) : (
          <div class="cp-ob-body">
            <p class="cp-ob-lead" role="status">
              {waiting ? 'Close the Microsoft window to cancel.' : 'Signed in with Microsoft'}
            </p>
            {waiting && <Ring size={24} />}
            {!waiting && <Next label="Continue" disabled={!ready} />}
            {!waiting && canSignIn && (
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
      {children}
      {!waiting && <Back onClick={onBack} />}
    </>
  );
}
