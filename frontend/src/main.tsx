import { render } from 'preact';
import './app/styles';
import { App } from './app/App';
import { startApplicationBootstrap } from './app/bootstrap';
import { initErrorReporting } from './app/error-reporting';
import { Sound } from './app/sound';
import { hasNativeDesktopRuntime } from './platform/native';
import { installWindowChrome } from './app/shell/window';
import { reloadApplication, saveEditsOnClose } from './settings/autosave';

async function init(): Promise<void> {
  initErrorReporting();
  await installWindowChrome();

  render(<App />, document.getElementById('app')!);
  void saveEditsOnClose();

  window.addEventListener(
    'keydown',
    (event) => {
      if (!hasNativeDesktopRuntime()) return;
      if (event.key === 'F5' || ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'r')) {
        event.preventDefault();
        event.stopImmediatePropagation();
        void reloadApplication();
      }
    },
    true,
  );

  await startApplicationBootstrap();

  const activateSound = (): void => {
    if (Sound.enabled) Sound.activate();
  };
  window.addEventListener('pointerdown', activateSound, { once: true, capture: true });
  window.addEventListener('touchstart', activateSound, { once: true, capture: true });
  window.addEventListener('keydown', activateSound, { once: true, capture: true });
}

void init();
