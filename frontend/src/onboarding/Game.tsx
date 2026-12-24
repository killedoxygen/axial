import type { ComponentChildren, JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { LOADER_LABELS } from '../create/defaults';
import { LoaderLogo } from '../create/loader-logos';
import { rankVersions } from '../create/search';
import { LauncherMark } from '../import/launchers';
import { Button } from '../ui/Atoms';
import { Icon, type IconName } from '../ui/Icons';
import { useChoiceNavigation } from '../ui/use-choice-navigation';
import { Dial } from './Dial';
import { Face } from './Face';
import { listVersions, LOADERS, versionFor, versionsFor, type FirstGame } from './first-game';
import type { Identity } from './use-identity';

type Action = { label: string; icon: IconName };

/** `focus` is the part of the picture a closed panel shows, from its left edge to its right. */
const picks: { value: FirstGame['pick']; title: string; focus: number }[] = [
  { value: 'before', title: 'Same as before', focus: 0.62 },
  { value: 'plain', title: 'Minecraft', focus: 0.42 },
  { value: 'shaders', title: 'With shaders', focus: 0.64 },
  { value: 'mods', title: 'With mods', focus: 0.49 },
  { value: 'pack', title: 'A modpack', focus: 0.45 },
  { value: 'old', title: 'An older version', focus: 0.5 },
];

const picture = (pick: FirstGame['pick']): string => `play/${pick}.webp`;
const pictures: HTMLImageElement[] = [];

/** Fetched and decoded a step early, so the panels never arrive empty. */
export function loadPictures(): void {
  if (pictures.length) return;
  for (const { value } of picks) {
    const image = new Image();
    image.src = picture(value);
    void image.decode().catch(() => undefined);
    pictures.push(image);
  }
}

/** What a choice can still change, set as plainly as the words above it. */
function Word({
  children,
  label,
  icon,
  open,
  onClick,
}: {
  children: ComponentChildren;
  label?: string;
  icon?: IconName;
  open?: boolean;
  onClick: (event: MouseEvent) => void;
}): JSX.Element {
  return (
    <button type="button" class="cp-ob-word" aria-label={label} aria-expanded={open} onClick={onClick}>
      {icon && <Icon name={icon} size={15} stroke={2} />}
      {children}
      {open !== undefined && <Icon name="chevron-down" size={14} stroke={2.4} />}
    </button>
  );
}

export function GameStep({
  identity,
  game,
  busy,
  error,
  onGame,
  onFile,
}: {
  identity: Identity;
  game: FirstGame;
  busy: boolean;
  error: string | null;
  onGame: (game: FirstGame) => void;
  onFile: () => void;
}): JSX.Element {
  useEffect(listVersions, []);
  const [dial, setDial] = useState<'loader' | 'version' | null>(null);
  const word = useRef<EventTarget | null>(null);
  /** Always five. An older version can also be picked under Minecraft, so that picture is the one to make room. */
  const panels = picks.filter(({ value }) => value !== (game.before.length ? 'old' : 'before'));
  const buttonProps = useChoiceNavigation(panels, game.pick, (pick) => {
    setDial(null);
    onGame({ ...game, pick });
  });
  const versions = versionsFor(game);
  const version = versionFor(game, versions);
  const turn = (what: typeof dial, label: string, text: string): JSX.Element => (
    <Word
      label={label}
      open={dial === what}
      onClick={(event) => {
        word.current = event.currentTarget;
        setDial(what);
      }}
    >
      {text}
    </Word>
  );
  const closeDial = (): void => {
    setDial(null);
    if (word.current instanceof HTMLElement) word.current.focus({ preventScroll: true });
  };
  const release = version && turn('version', `Minecraft version ${version.displayName}`, version.displayName);
  const install: Action = { label: 'Install', icon: 'download' };
  const about: Record<FirstGame['pick'], { text: string; words: ComponentChildren; go: Action }> = {
    before: {
      text: 'Your worlds and mods.',
      // More would not fit beside the button.
      words: game.before
        .slice(0, 6)
        .map(({ launcher, name }) => <LauncherMark key={launcher} launcher={launcher} name={name} />),
      go: { label: 'Bring over', icon: 'copy' },
    },
    plain: { text: 'Just as it comes.', words: release, go: install },
    shaders: { text: 'New light, water and skies.', words: release, go: install },
    mods: {
      text: 'A loader, then your own mods.',
      words: (
        <>
          {turn('loader', `Loader ${LOADER_LABELS[game.loader]}`, LOADER_LABELS[game.loader])}
          {release}
        </>
      ),
      go: install,
    },
    pack: {
      text: 'Hundreds of mods, all set up.',
      words: (
        <Word icon="folder" onClick={onFile}>
          Open a file
        </Word>
      ),
      go: { label: 'Browse', icon: 'compass' },
    },
    old: { text: 'The one you grew up with.', words: release, go: install },
  };
  const { text, words, go } = about[game.pick];

  return (
    <div class="cp-ob-pane cp-ob-play">
      <div class="cp-ob-slot">
        <div class="cp-ob-player">
          <Face identity={identity} />
        </div>
      </div>
      <h1>What are you playing?</h1>
      <div class="cp-ob-games" role="radiogroup" aria-label="What are you playing?">
        {panels.map(({ value, title, focus }, i) => {
          const open = value === game.pick;
          return (
            <div key={value} class="cp-ob-pick" data-open={open} style={{ '--i': i, '--focus': focus }}>
              <img src={picture(value)} alt="" decoding="sync" />
              <button type="button" role="radio" aria-checked={open} aria-label={title} {...buttonProps(i)} />
              {open && dial === 'version' && version && (
                <Dial
                  label="Minecraft version"
                  values={versions.map(({ id }) => id)}
                  value={version.id}
                  find={(typed) => rankVersions(versions, typed)[0]?.id}
                  onChange={(id) => onGame({ ...game, asked: { ...game.asked, [game.pick]: id } })}
                  onClose={closeDial}
                >
                  {(id) => versions.find((row) => row.id === id)?.displayName}
                </Dial>
              )}
              {open && dial === 'loader' && (
                <Dial
                  label="Loader"
                  values={LOADERS}
                  value={game.loader}
                  find={(typed) => LOADERS.find((name) => name.startsWith(typed))}
                  onChange={(next) => onGame({ ...game, loader: next })}
                  onClose={closeDial}
                >
                  {(name) => (
                    <>
                      <LoaderLogo loader={name} size={18} class="cp-cr-loader-mark" />
                      {LOADER_LABELS[name]}
                    </>
                  )}
                </Dial>
              )}
              <div class="cp-ob-pick-foot">
                <div class="cp-ob-pick-text">
                  <b>{title}</b>
                  {open && (error ? <p role="alert">{error}</p> : <p>{text}</p>)}
                  {open && <div class="cp-ob-words">{words}</div>}
                </div>
                {open && (
                  <Button type="submit" size="lg" sound={false} icon={go.icon} busy={busy} disabled={busy}>
                    {go.label}
                  </Button>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
