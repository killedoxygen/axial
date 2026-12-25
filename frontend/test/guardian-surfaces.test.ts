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
import type { SessionViewModel } from '../src/generated/SessionViewModel';

function launchViewModel(stateId: string, label: string, overrides: Partial<SessionViewModel> = {}): SessionViewModel {
  return {
    state_id: stateId,
    label,
    progress_pct: 88,
    terminal: false,
    playing: false,
    process_live: false,
    can_stop: false,
    ...overrides,
  };
}

test('launch action presentation follows backend launch, install, blocked, queued, and progress states', () => {
  const base = { installQueued: false, installQueuedView: undefined, installProgress: null, preparing: null };
  assert.deepEqual(
    launchActionPresentation({
      ...base,
      launchAction: {
        quick_play: false,
        state_id: 'launch_ready',
        label: 'Launch',
        tone: 'ok',
        launchable: true,
        primary_action: 'launch',
      },
    }),
    {
      progress: null,
      usesInstallAction: false,
      blocked: false,
      label: 'Launch',
      icon: 'play',
      pct: 0,
      disabled: false,
    },
  );

  const install = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'install_required',
      label: 'Install required files',
      tone: 'warn',
      launchable: false,
      primary_action: 'install',
    },
  });
  assert.equal(install.label, 'Install required files');
  assert.equal(install.icon, 'download');
  assert.equal(install.usesInstallAction, true);
  assert.equal(install.disabled, false);

  const blocked = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'repair_required',
      label: 'Repair required',
      tone: 'err',
      launchable: false,
      primary_action: 'blocked',
      disabled_reason: 'Backend-authored repair guidance.',
    },
  });
  assert.equal(blocked.label, 'Repair required');
  assert.equal(blocked.icon, 'alert');
  assert.equal(blocked.blocked, true);
  assert.equal(blocked.disabled, true);

  const queued = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'install_required',
      label: 'Install',
      tone: 'warn',
      launchable: false,
      primary_action: 'install',
    },
    installQueued: true,
    installQueuedView: { title: 'Retry queued', summary: 'Backend queue summary.' },
  });
  assert.equal(queued.label, 'Retry queued');
  assert.equal(queued.icon, 'clock');
  assert.equal(queued.disabled, true);

  const progress = launchActionPresentation({
    ...base,
    launchAction: {
      quick_play: false,
      state_id: 'launch_ready',
      label: 'Launch',
      tone: 'ok',
      launchable: true,
      primary_action: 'launch',
    },
    preparing: {
      status: 'preparing',
      instanceId: 'instance-a',
      label: 'Backend launch preparation',
    },
  });
  assert.equal(progress.label, 'Backend launch preparation');
  assert.equal(progress.progress?.determinate, false);
  assert.equal(progress.disabled, true);
});

test('launch session presentation distinguishes active recovery from a live process', () => {
  const session = (state: string, viewModel: SessionViewModel) =>
    ({ session_id: `session-${state}`, view_model: viewModel }) as SessionSnapshot;

  const recovering = session('recovering', launchViewModel('recovering', 'Guardian is repairing startup'));
  assert.equal(launchSessionIsPlaying(recovering), false);
  assert.equal(launchSessionCanStop(recovering), false);
  assert.equal(launchSessionHasLiveProcess(recovering), false);
  assert.equal(launchSessionActivityLabel(recovering), 'Guardian is repairing startup');

  for (const state of ['queued', 'planning', 'preparing', 'settling']) {
    const label = state === 'settling' ? 'Finalizing session' : 'Preparing launch';
    const current = session(state, launchViewModel(state, label));
    assert.equal(launchSessionIsPlaying(current), false, state);
    assert.equal(launchSessionCanStop(current), false, state);
    assert.equal(launchSessionHasLiveProcess(current), false, state);
  }
  for (const state of ['starting', 'monitoring']) {
    const current = session(
      state,
      launchViewModel(state, 'Starting Minecraft', { process_live: true, can_stop: true }),
    );
    assert.equal(launchSessionIsPlaying(current), false, state);
    assert.equal(launchSessionCanStop(current), true, state);
    assert.equal(launchSessionHasLiveProcess(current), true, state);
  }
  for (const state of ['running', 'degraded']) {
    const label = state === 'degraded' ? 'Running with warnings' : 'Playing';
    const current = session(
      state,
      launchViewModel(state, label, { playing: true, process_live: true, can_stop: true }),
    );
    assert.equal(launchSessionIsPlaying(current), true, state);
    assert.equal(launchSessionCanStop(current), true, state);
    assert.equal(launchSessionHasLiveProcess(current), true, state);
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
