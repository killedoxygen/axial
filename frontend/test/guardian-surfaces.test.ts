import assert from 'node:assert/strict';
import test from 'node:test';

import { createResultToastMessage } from '../src/create/presenters';
import { installQueueNoticePresentation } from '../src/install/presenters';
import {
  launchActionPresentation,
  launchSessionActivityLabel,
  launchSessionCanStop,
  launchSessionHasLiveProcess,
  launchSessionIsPlaying,
} from '../src/launch/presenters';
import type { InstallQueueNoticeViewModel } from '../src/generated/InstallQueueNoticeViewModel';
import type { SessionSnapshot } from '../src/generated/SessionSnapshot';

test('launch action presentation follows backend launch, install, queued, and progress states', () => {
  const base = { installQueued: false, installing: false, preparing: null };
  assert.deepEqual(
    launchActionPresentation({
      ...base,
      launchAction: {
        quick_play: false,
        state_id: 'launch_ready',
        label: 'Play',
        primary_action: 'launch',
      },
    }),
    {
      usesInstallAction: false,
      label: 'Play',
      icon: 'play',
      disabled: false,
    },
  );

  const install = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'install_required',
      label: 'Install required files',
      primary_action: 'install',
    },
  });
  assert.equal(install.label, 'Install required files');
  assert.equal(install.icon, 'download');
  assert.equal(install.usesInstallAction, true);
  assert.equal(install.disabled, false);

  const queued = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'install_required',
      label: 'Install',
      primary_action: 'install',
    },
    installQueued: true,
  });
  assert.equal(queued.label, 'Queued');
  assert.equal(queued.icon, 'clock');
  assert.equal(queued.disabled, true);

  const progress = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'launch_ready',
      label: 'Play',
      primary_action: 'launch',
    },
    preparing: {
      status: 'preparing',
      instanceId: 'instance-a',
      label: 'Backend launch preparation',
    },
  });
  assert.equal(progress.label, 'Backend launch preparation');
  assert.equal(progress.disabled, true);
});

test('launch session presentation tells a live process from a playing game', () => {
  const session = (label: string, playing: boolean, live: boolean): SessionSnapshot =>
    ({
      process_alive: live,
      stop_allowed: live,
      view_model: { label, terminal: false, playing },
    }) as SessionSnapshot;

  for (const [label, playing, live] of [
    ['Finishing session', false, false],
    ['Starting Minecraft', false, true],
    ['Playing', true, true],
  ] as const) {
    const current = session(label, playing, live);
    assert.equal(launchSessionIsPlaying(current), playing, label);
    assert.equal(launchSessionCanStop(current), live, label);
    assert.equal(launchSessionHasLiveProcess(current), live, label);
    assert.equal(launchSessionActivityLabel(current), label);
  }
});

test('install queue notices render backend copy and backend action tone for every current notice state', () => {
  for (const tone of ['info', 'ok', 'warn', 'err', 'mute'] as const) {
    const notice: InstallQueueNoticeViewModel = {
      state_id: 'queued',
      tone,
      message: ' Queued ',
      detail: ' Waiting for files. ',
    };
    assert.deepEqual(installQueueNoticePresentation(notice), { message: 'Queued', tone, detail: 'Waiting for files.' });
  }
  assert.equal(installQueueNoticePresentation({ state_id: 'idle', tone: 'info', message: '   ' }), null);
});

test('create surfaces preserve backend display copy', () => {
  assert.equal(
    createResultToastMessage({
      state_id: 'created',
      tone: 'ok',
      title: 'Instance created',
      summary: 'Instance created.',
      detail: 'Install queued.',
    }),
    'Instance created. Install queued.',
  );
});
