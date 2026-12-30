import type { JSX } from 'preact';
import { Icon } from '../ui/Icons';
import { Music, musicStateVersion } from './music';

export function MusicWidget(): JSX.Element | null {
  musicStateVersion.value;

  const on = Music.enabled;
  const playing = Music.playing;

  return (
    <div class={`cp-music-widget cp-nodrag${on ? ' cp-music-widget--on' : ''}`}>
      <button
        class="cp-music-btn"
        data-sound={on ? 'off' : 'on'}
        data-active={on}
        aria-label={on ? 'Pause music' : 'Play music'}
        title={on ? (playing ? 'Playing ambient music' : 'Music on') : 'Music off'}
        onClick={() => Music.toggle()}
      >
        {on && playing ? (
          <span class="cp-music-eq" aria-hidden="true">
            <span style={{ animationDelay: '0ms' }} />
            <span style={{ animationDelay: '120ms' }} />
            <span style={{ animationDelay: '240ms' }} />
            <span style={{ animationDelay: '360ms' }} />
          </span>
        ) : (
          <Icon name={on ? 'music' : 'music-off'} size={14} stroke={1.8} />
        )}
      </button>
      {on && (
        <button
          class="cp-music-btn cp-music-btn--skip"
          data-sound="flip"
          aria-label="Next track"
          title="Next track"
          onClick={() => Music.nextTrack()}
        >
          <Icon name="player-skip" size={13} stroke={1.8} />
        </button>
      )}
    </div>
  );
}
