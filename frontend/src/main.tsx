import { render } from 'preact';
import './app/styles';
import { App } from './app/App';
import { startApplicationBootstrap } from './app/bootstrap';
import { initErrorReporting } from './app/error-reporting';
import { Sound } from './app/sound';
import {
  hasNativeDesktopRuntime,
  isRecord,
  nativeDesktopCloseBlockedEventName,
  onNativeEvent,
} from './platform/native';
import { installWindowChrome } from './app/shell/window';
import { toast } from './app/toast';
import { reloadApplication, saveEditsOnClose } from './settings/autosave';

async function init(): Promise<void> {
  initErrorReporting();
  await installWindowChrome();

  render(<App />, document.getElementById('app')!);
  registerNativeCloseBlockedToast();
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

function registerNativeCloseBlockedToast(): void {
  if (!hasNativeDesktopRuntime()) return;
  void onNativeEvent(nativeDesktopCloseBlockedEventName, (data) => {
    const record = isRecord(data) ? data : {};
    const message =
      typeof record.error === 'string' && record.error.trim()
        ? record.error.trim()
        : "Axial can't close while a game or an installation is running.";
    toast(message, 'warn');
  }).catch((err: unknown) => {
    console.error('Failed to register native close guard listener', err);
  });
}

void init();
