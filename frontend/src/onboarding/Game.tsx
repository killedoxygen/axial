import type { ComponentChildren, JSX } from 'preact';
import { useEffect } from 'preact/hooks';
import { listViews } from '../create/catalog';
import { LOADER_LABELS, LOADER_TAGLINES } from '../create/defaults';
import { LoaderLogo } from '../create/loader-logos';
import { sourceIdFromLoaderKey } from '../create/versions';
import { Button } from '../ui/Atoms';
import type { IconName } from '../ui/Icons';
import { useChoiceNavigation } from '../ui/use-choice-navigation';
import { Face } from './Face';
import { latestVersion, LOADERS, VERSIONS, type FirstGame } from './first-game';
import type { Identity } from './use-identity';

type Action = { label: string; icon: IconName };

/** `focus` is the part of the picture a closed panel shows, from its left edge to its right. */
const picks: { value: FirstGame['pick']; title: string; focus: number }[] = [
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

function Options<T extends string>({
  label,
  values,
  value,
  onChange,
  name,
  children,
}: {
  label: string;
  values: readonly T[];
  value: T;
  onChange: (value: T) => void;
  name: (value: T) => { label: string; title?: string };
  children: (value: T) => ComponentChildren;
}): JSX.Element {
  const buttonProps = useChoiceNavigation(
    values.map((item) => ({ value: item })),
    value,
    onChange,
  );
  return (
    <div class="cp-ob-options" role="radiogroup" aria-label={label}>
      {values.map((item, i) => (
        <button
          key={item}
          type="button"
          role="radio"
          aria-checked={item === value}
          aria-label={name(item).label}
          title={name(item).title}
          {...buttonProps(i)}
        >
          {children(item)}
        </button>
      ))}
    </div>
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
  useEffect(() => listViews(['vanilla', ...LOADERS.map(sourceIdFromLoaderKey)]), []);
  const buttonProps = useChoiceNavigation(picks, game.pick, (pick) => onGame({ ...game, pick }));
  const latest = latestVersion('vanilla')?.display_name;
  const install: Action = { label: 'Install', icon: 'download' };
  const about: Record<FirstGame['pick'], { text: string; go: Action }> = {
    plain: {
      text: latest ? `Version ${latest}, just as it comes.` : 'The newest version, just as it comes.',
      go: install,
    },
    shaders: { text: 'New light, water and skies, ready to play.', go: install },
    mods: { text: 'Start with a loader, then choose what to add.', go: { label: 'Choose mods', icon: 'compass' } },
    pack: { text: 'Hundreds of mods, already set up to work together.', go: { label: 'Browse', icon: 'compass' } },
    old: {
      text: 'The one you grew up with, or the one your friends still play.',
      go: game.version === 'more' ? { label: 'Choose', icon: 'plus' } : install,
    },
  };
  const { text, go } = about[game.pick];

  return (
    <div class="cp-ob-pane cp-ob-play">
      <div class="cp-ob-slot">
        <div class="cp-ob-player">
          <Face identity={identity} />
        </div>
      </div>
      <h1>What are you playing?</h1>
      <div class="cp-ob-games" role="radiogroup" aria-label="What are you playing?">
        {picks.map(({ value, title, focus }, i) => {
          const open = value === game.pick;
          return (
            <div key={value} class="cp-ob-pick" data-open={open} style={{ '--i': i, '--focus': focus }}>
              <img src={picture(value)} alt="" decoding="sync" />
              <button type="button" role="radio" aria-checked={open} aria-label={title} {...buttonProps(i)} />
              <div class="cp-ob-pick-foot">
                <div class="cp-ob-pick-text">
                  <b>{title}</b>
                  {open && (error ? <p role="alert">{error}</p> : <p>{text}</p>)}
                </div>
                {open && (
                  <div class="cp-ob-pick-go">
                    {value === 'mods' && (
                      <Options
                        label="Loader"
                        values={LOADERS}
                        value={game.loader}
                        onChange={(loader) => onGame({ ...game, loader })}
                        name={(loader) => ({ label: LOADER_LABELS[loader], title: LOADER_TAGLINES[loader] })}
                      >
                        {(loader) => (
                          <>
                            <LoaderLogo loader={loader} size={18} class="cp-cr-loader-mark" />
                            {loader === game.loader && <span>{LOADER_LABELS[loader]}</span>}
                          </>
                        )}
                      </Options>
                    )}
                    {value === 'old' && (
                      <Options
                        label="Version"
                        values={VERSIONS}
                        value={game.version}
                        onChange={(version) => onGame({ ...game, version })}
                        name={(version) => ({ label: version === 'more' ? 'More versions' : version })}
                      >
                        {(version) => (version === 'more' ? 'More' : version)}
                      </Options>
                    )}
                    {value === 'pack' && (
                      <Button variant="secondary" size="lg" icon="folder" onClick={onFile}>
                        Open a file
                      </Button>
                    )}
                    <Button type="submit" size="lg" sound={false} icon={go.icon} busy={busy} disabled={busy}>
                      {go.label}
                    </Button>
                  </div>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
