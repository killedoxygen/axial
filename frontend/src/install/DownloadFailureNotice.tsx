import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { Button, Notice } from '../ui/Atoms';
import { Modal, ModalContent, ModalTitle } from '../ui/Modal';
import { openRosettaInstaller } from '../platform/native';
import { retryFailedInstall, type DownloadFailure } from './queue';

export function formatFailureTime(timestamp: number): string {
  return new Date(timestamp).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}

const command = 'softwareupdate --install-rosetta';

type Recovery = { failure: DownloadFailure; onCheck?: never } | { failure?: never; onCheck: () => void };

export function InstallRecovery({ failure, onCheck, inDownloads }: Recovery & { inDownloads?: boolean }): JSX.Element {
  const size = inDownloads ? 'sm' : 'lg';
  const [step, setStep] = useState<'opening' | 'prompt' | 'manual'>();
  const [copy, setCopy] = useState<'copied' | 'manual'>();
  const open = async (): Promise<void> => {
    setStep('opening');
    setCopy(undefined);
    setStep((await openRosettaInstaller()) ? 'prompt' : 'manual');
  };
  const copyCommand = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(command);
      setCopy('copied');
    } catch {
      setCopy('manual');
    }
  };
  const showing = step === 'prompt' || step === 'manual';
  const rosetta = !failure || failure.viewModel.state_id === 'rosetta_required';
  const retry = failure?.viewModel.retry_action;
  const next = (
    <Button
      variant={rosetta && !showing ? 'secondary' : 'primary'}
      size={showing ? 'md' : size}
      icon={failure ? 'refresh' : undefined}
      disabled={failure && retry?.enabled !== true}
      title={retry?.disabled_reason || undefined}
      onClick={() => {
        setStep(undefined);
        if (failure) retryFailedInstall(failure);
        else onCheck();
      }}
    >
      {failure ? retry?.label || 'Retry install' : 'Check again'}
    </Button>
  );
  if (!rosetta) return next;
  return (
    <>
      <Button size={size} busy={step === 'opening'} disabled={step === 'opening'} onClick={open}>
        Set up Rosetta…
      </Button>
      {!showing && inDownloads && next}
      {showing && (
        <Modal open onOpenChange={() => setStep(undefined)}>
          <ModalContent className="cp-dialog cp-pop cp-rosetta" aria-label="Set up Rosetta">
            <ModalTitle>Set up Rosetta</ModalTitle>
            <p class="cp-dialog-body">
              Rosetta lets this version of Minecraft run on your Mac.{' '}
              {step === 'prompt'
                ? 'Follow the instructions from macOS, then return here.'
                : 'The installer didn’t open. Try these steps instead.'}
            </p>
            <details open={step === 'manual'}>
              <summary data-autofocus>
                {step === 'prompt' ? 'No installer appeared?' : 'Install using Terminal'}
              </summary>
              <ol>
                <li>Press Command + Space, type Terminal and press Return.</li>
                <li>Copy this command, paste it into Terminal and press Return.</li>
              </ol>
              <div class="cp-rosetta-command">
                <code>{command}</code>
                <Button icon="copy" variant="secondary" size="sm" onClick={copyCommand}>
                  {copy === 'copied' ? 'Copied' : 'Copy'}
                </Button>
              </div>
              <span role="status">{copy === 'manual' && 'Select the command and press Command + C to copy it.'}</span>
              <p>Follow Apple’s instructions, then return here.</p>
            </details>
            <div class="cp-dialog-actions">{next}</div>
          </ModalContent>
        </Modal>
      )}
    </>
  );
}

export function DownloadFailureNotice({ failure }: { failure: DownloadFailure }): JSX.Element {
  const view = failure.viewModel;
  const extraDetails = view.details.slice(1);

  return (
    <Notice tone={view.tone} title={view.title || failure.displayName || 'Install failed'}>
      <p>
        {view.state_id === 'rosetta_required'
          ? 'This version of Minecraft uses Intel software. Rosetta lets it run on this Mac.'
          : view.summary || 'Install failed.'}
      </p>
      {view.detail && <p>{view.detail}</p>}
      {extraDetails.length > 0 && (
        <div class="cp-notice-details">
          <ul>
            {extraDetails.map((detail) => (
              <li key={detail}>{detail}</li>
            ))}
          </ul>
        </div>
      )}
    </Notice>
  );
}
