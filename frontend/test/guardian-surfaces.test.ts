import assert from 'node:assert/strict';
import test from 'node:test';

import { createResultToastMessage } from '../src/create/presenters';
import { installQueueNoticePresentation } from '../src/install/presenters';
import { launchActionPresentation } from '../src/launch/presenters';
import type { InstallQueueNoticeViewModel } from '../src/generated/InstallQueueNoticeViewModel';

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

test('install queue notices render backend copy and backend action tone for every current notice state', () => {
  for (const tone of ['info', 'ok', 'warn', 'err', 'mute'] as const) {
    const notice: InstallQueueNoticeViewModel = {
      tone,
      message: ' Queued ',
      detail: ' Waiting for files. ',
    };
    assert.deepEqual(installQueueNoticePresentation(notice), { message: 'Queued', tone, detail: 'Waiting for files.' });
  }
  assert.equal(installQueueNoticePresentation({ tone: 'info', message: '   ' }), null);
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
