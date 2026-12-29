import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Button, Fact, IconButton, Input, Notice } from '../ui/Atoms';
import { Face } from '../ui/Face';
import { Field } from '../ui/Field';
import { InstanceTile } from '../ui/InstanceVisual';
import { Icon } from '../ui/Icons';
import { Modal, ModalContent } from '../ui/Modal';
import { SelectField } from '../ui/Select';
import { closeCreate, createModpack, createOpen, createQuick, navigate } from '../app/route';
import { LoaderTiles } from './LoaderTiles';
import { Options } from './Options';
import { StagedPicks } from './StagedPicks';
import { VersionPicker } from './VersionPicker';
import { useModpackFileImport } from './modpack-file';
import { useCreateForm, type CreateForm } from './use-create-form';

export function CreateView(): JSX.Element {
  return (
    <Modal
      open={createOpen.value}
      onOpenChange={(next: boolean) => {
        if (!next) closeCreate();
      }}
    >
      <ModalContent
        className="cp-cr-card"
        aria-label="Create instance"
        aria-describedby={undefined}
        showCloseButton={false}
      >
        {/* An identified modpack file reopens the card in its setup mode. */}
        <CreateCard
          key={
            createModpack.value
              ? `${createModpack.value.canonical_id}:${createModpack.value.version_id}`
              : (createQuick.value?.selectionId ?? 'new')
          }
        />
      </ModalContent>
    </Modal>
  );
}

/** Its versions of the loader: the newest that fits, until another is chosen. */
function LoaderBuild({ build }: { build: CreateForm['loaderBuild'] }): JSX.Element {
  const { loaded, error } = build;
  return (
    <SelectField
      value={build.value}
      onChange={build.choose}
      options={loaded ? build.options : []}
      placeholder={error ? 'Not available' : 'Loading versions'}
      disabled={!loaded}
      ariaLabel="Loader version"
    />
  );
}

function Notices({ form, packError }: { form: CreateForm; packError: string | null }): JSX.Element | null {
  const { pack, draft, staged, versions, notices } = form;
  const shown = [
    form.lowSpace && (
      <Notice
        key="space"
        tone="warn"
        role="alert"
        title="Free up disk space before installing Minecraft."
        actions={
          <Button variant="secondary" onClick={form.recheckSpace}>
            Try again
          </Button>
        }
      />
    ),
    form.loaderBuild.error && (
      <Notice
        key="build"
        tone="err"
        role="alert"
        title={form.loaderBuild.error}
        actions={
          <Button variant="secondary" onClick={form.loaderBuild.retry}>
            Try again
          </Button>
        }
      />
    ),
    packError && <Notice key="pack" tone="err" role="alert" title={packError} />,
    draft && staged.error && (
      <Notice
        key="draft"
        tone="err"
        role="alert"
        title="Could not check what your picks support"
        actions={
          staged.retry && (
            <Button variant="secondary" onClick={staged.retry}>
              Try again
            </Button>
          )
        }
      >
        <p>{staged.error}</p>
      </Notice>
    ),
    !pack && draft && staged.candidates?.length === 0 && (
      <Notice key="common" tone="warn" role="alert" title="These picks share no common version">
        <p>Remove one of them in Discover.</p>
      </Notice>
    ),
    !versions.loading && versions.error && (
      <Notice
        key="view"
        tone="err"
        role="alert"
        title="Minecraft versions did not load"
        actions={
          <Button variant="secondary" onClick={versions.reload}>
            Try again
          </Button>
        }
      >
        <p>{versions.error}</p>
      </Notice>
    ),
    ...notices.map((notice) => {
      const tone = notice.tone;
      return (
        <Notice
          key={notice.state_id}
          tone={tone}
          role={tone === 'warn' || tone === 'err' ? 'alert' : 'status'}
          title={notice.message}
          actions={
            <Button variant="secondary" onClick={versions.reload} disabled={versions.loading}>
              Try again
            </Button>
          }
        >
          {notice.detail && <p>{notice.detail}</p>}
        </Notice>
      );
    }),
  ].filter(Boolean);
  return shown.length > 0 ? <div class="cp-cr-notices">{shown}</div> : null;
}

function CreateCard(): JSX.Element {
  const form = useCreateForm();
  const { pack, draft, identity, versions } = form;
  const [versionsOpen, setVersionsOpen] = useState(false);
  const versionRef = useRef<HTMLInputElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const packFile = useModpackFileImport(rootRef, !pack);

  useEffect(() => {
    const handler = (e: KeyboardEvent): void => {
      if (e.defaultPrevented || form.submitting) return;
      const target = e.target as HTMLElement | null;
      const inField = target != null && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA');
      if (e.key === 'Enter' && (e.ctrlKey || (!inField && target?.tagName !== 'BUTTON'))) {
        if (form.canCreate) {
          e.preventDefault();
          void form.submit();
        }
        return;
      }
      if (e.key === '/' && !inField && !pack) {
        e.preventDefault();
        setVersionsOpen(true);
        versionRef.current?.focus();
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [form.canCreate, form.submitting, form.submit, pack]);

  return (
    <div class="cp-cr" ref={rootRef} data-drop={packFile.dropActive || undefined} {...packFile.dropHandlers}>
      {packFile.input}
      <header class="cp-cr-head">
        <h1>{pack ? 'Set up modpack' : 'New instance'}</h1>
        <IconButton icon="x" tooltip="Close (Esc)" onClick={closeCreate} />
      </header>

      <div class="cp-cr-who">
        <div class="cp-cr-art">
          <InstanceTile inst={identity.preview} />
          <button
            type="button"
            class="cp-cr-reroll"
            title="Shuffle colors"
            aria-label="Shuffle colors"
            onClick={identity.shuffleColor}
          >
            <Icon name="refresh" size={11} stroke={2.4} />
          </button>
        </div>
        <Input value={identity.name} onChange={identity.rename} placeholder={identity.placeholder} ariaLabel="Name" />
      </div>

      {pack ? (
        <Field name="Runs on">
          <Fact>
            {form.source.label} {pack.minecraft}
          </Fact>
        </Field>
      ) : (
        <>
          <Field name="Loader">
            <LoaderTiles source={form.source} />
          </Field>
          <div class="cp-cr-pair">
            <Field name="Minecraft">
              <VersionPicker
                versions={versions}
                open={versionsOpen}
                onOpenChange={setVersionsOpen}
                inputRef={versionRef}
                onCreate={() => void form.submit()}
              />
            </Field>
            {form.loaderBuild.shown && (
              <Field name={form.source.label}>
                <LoaderBuild build={form.loaderBuild} />
              </Field>
            )}
          </div>
        </>
      )}

      {draft && (
        <Field name="Your picks">
          <StagedPicks draft={draft} dropped={form.staged.dropped} />
        </Field>
      )}

      <Options options={form.options} />

      <Notices form={form} packError={packFile.error} />

      <footer class="cp-cr-foot">
        {!pack && !draft && (
          <>
            <Button
              variant="ghost"
              icon="folder"
              title="Set up an instance from a .mrpack file"
              busy={packFile.busy}
              disabled={packFile.busy}
              onClick={packFile.pick}
            >
              From a file
            </Button>
            <Button
              variant="ghost"
              icon="copy"
              onClick={() => {
                closeCreate();
                navigate({ name: 'import' });
              }}
            >
              From another launcher
            </Button>
          </>
        )}
        <span class="cp-head-fill" />
        <Button busy={form.submitting} disabled={!form.canCreate} sound="affirm" onClick={() => void form.submit()}>
          {pack ? 'Create and install' : 'Create'}
        </Button>
      </footer>

      {packFile.dropActive && (
        <div class="cp-cr-drop" aria-hidden="true">
          <Face size={48} />
          Drop to import this modpack
        </div>
      )}
    </div>
  );
}
