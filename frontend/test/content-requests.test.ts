import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { basename, dirname, resolve } from 'node:path';
import test from 'node:test';
import vm from 'node:vm';
import type { ResolutionSelection } from '../src/generated/ResolutionSelection';
import type { ModpackFilesPlan } from '../src/generated/ModpackFilesPlan';
import type { EnrichedInstance } from '../src/generated/EnrichedInstance';

type ApiCall = [method: string, path: string, body?: unknown];
type PickerProps = Parameters<typeof import('../src/discover/ModpackPicker').ModpackPicker>[0];
type ViewNode = { type: unknown; props: Record<string, unknown> };
const frontend = basename(process.cwd()) === 'frontend' ? process.cwd() : resolve(process.cwd(), 'frontend');
const dependencies = createRequire(resolve(frontend, 'package.json'));
const ts: typeof import('typescript') = dependencies('typescript');

function deferred<T>() {
  let resolveValue!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => {
    resolveValue = yes;
    reject = no;
  });
  return { promise, resolve: resolveValue, reject };
}

function plan(files = ['a', 'b'], installed: string[] = []): ModpackFilesPlan {
  return {
    canonical_id: 'modrinth:pack',
    version_id: 'pack-version',
    name: 'Example pack',
    minecraft: '1.21.1',
    files: files.map((name) => ({
      selection_id: name,
      filename: `${name}.jar`,
      kind: 'mod',
      title: name,
      identified: true,
      compatible: true,
      installed: installed.includes(name),
    })),
  };
}

function harness() {
  const calls: ApiCall[] = [];
  const notices: unknown[][] = [];
  const io = {
    post: async (_call: ApiCall): Promise<unknown> => ({ started_install: null, notice: null }),
    plan: async (_path: string): Promise<unknown> => plan(),
  };
  const cells: unknown[] = [];
  const effects = new Map<number, () => void | (() => void)>();
  const cleanups = new Map<number, () => void>();
  let cursor = 0;
  let closed = 0;
  let props: PickerProps = {
    open: true,
    instanceId: 'instance-a',
    canonicalId: 'modrinth:pack',
    onClose: () => {
      closed++;
    },
  };
  const hooks = {
    useState<T>(initial: T | (() => T)): [T, (next: T | ((value: T) => T)) => void] {
      const index = cursor++;
      if (!(index in cells)) cells[index] = typeof initial === 'function' ? (initial as () => T)() : initial;
      return [
        cells[index] as T,
        (next) => {
          cells[index] = typeof next === 'function' ? (next as (value: T) => T)(cells[index] as T) : next;
        },
      ];
    },
    useRef<T>(initial: T): { current: T } {
      const index = cursor++;
      if (!(index in cells)) cells[index] = { current: initial };
      return cells[index] as { current: T };
    },
    useMemo<T>(read: () => T): T {
      return read();
    },
    useEffect(effect: () => void | (() => void), deps: unknown[]): void {
      const index = cursor++;
      const previous = cells[index] as unknown[] | undefined;
      if (!previous || deps.some((value, i) => !Object.is(value, previous[i]))) effects.set(index, effect);
      cells[index] = deps;
    },
  };
  const mocks: Record<string, unknown> = {
    '@preact/signals': dependencies('@preact/signals'),
    'preact/hooks': hooks,
    'preact/jsx-runtime': dependencies('preact/jsx-runtime'),
    'platform/transport': {
      isApiError: (error: unknown) => error instanceof Error && error.name === 'ApiError',
      request: async (...args: ApiCall): Promise<unknown> => {
        calls.push(structuredClone(args));
        if (args[0] === 'POST') return io.post(args);
        assert.equal(args[0], 'GET');
        if (args[1].startsWith('/content/modpack/files?')) return io.plan(args[1]);
        throw new Error(`Unexpected content request: ${args[1]}`);
      },
    },
    'app/toast': {
      toast: (...args: unknown[]) => notices.push(args),
      showError: (...args: unknown[]) => notices.push(args),
      errMessage: (error: unknown) => (error instanceof Error ? error.message : String(error)),
    },
    'ui/Dialog': { showChoice: async () => null },
    'app/route': { route: { value: { name: 'instance', id: 'instance-a' } }, navigate: () => {} },
    'instances/detail/instance-actions': { openInstanceFolder: async () => {} },
    'ui/Art': { Art: 'Art' },
    'ui/Atoms': { Button: 'Button', Chip: 'Chip', Empty: 'Empty', Notice: 'Notice', Status: 'Status' },
    'ui/Modal': { Modal: 'Modal', ModalContent: 'ModalContent', ModalHeader: 'ModalHeader', ModalTitle: 'ModalTitle' },
    'ui/SelectionActionTray': { SelectionCheckbox: 'SelectionCheckbox' },
    'discover/shared': { KIND_ICON: {} },
  };
  const modules = new Map<string, { exports: object }>();
  const sourceRoot = resolve(frontend, 'src');
  const context = vm.createContext({ Error, URLSearchParams, structuredClone, setTimeout, clearTimeout });
  function load<T extends object>(path: string): T {
    if (mocks[path]) return mocks[path] as T;
    const existing = modules.get(path);
    if (existing) return existing.exports as T;
    const filename = resolve(sourceRoot, path + (path.endsWith('ModpackPicker') ? '.tsx' : '.ts'));
    const module = { exports: {} };
    modules.set(path, module);
    const output = ts.transpileModule(readFileSync(filename, 'utf8'), {
      fileName: filename,
      compilerOptions: {
        module: ts.ModuleKind.CommonJS,
        target: ts.ScriptTarget.ES2020,
        jsx: ts.JsxEmit.ReactJSX,
        jsxImportSource: 'preact',
      },
    });
    vm.runInContext(`(function(require, module, exports) {${output.outputText}\n})`, context, { filename })(
      (id: string): unknown => mocks[id] ?? load(resolve(dirname(filename), id).slice(sourceRoot.length + 1)),
      module,
      module.exports,
    );
    return module.exports as T;
  }
  const activity = load<typeof import('../src/content/activity')>('content/activity');
  const { ModpackPicker } = load<typeof import('../src/discover/ModpackPicker')>('discover/ModpackPicker');
  function render(next: Partial<PickerProps> = {}): unknown {
    props = { ...props, ...next };
    cursor = 0;
    return ModpackPicker(props);
  }
  return {
    calls,
    notices,
    io,
    activity,
    load,
    render,
    closed: () => closed,
    async settle(): Promise<unknown> {
      for (let attempt = 0; attempt < 4; attempt++) {
        render();
        for (const [index, effect] of effects) {
          effects.delete(index);
          cleanups.get(index)?.();
          const cleanup = effect();
          if (cleanup) cleanups.set(index, cleanup);
          else cleanups.delete(index);
        }
        await new Promise(setImmediate);
      }
      return render();
    },
    dispose(): void {
      for (const cleanup of cleanups.values()) cleanup();
    },
  };
}

test('mod updates are sent in batches, and a lost answer ends them without repeating one', async (t) => {
  const h = harness();
  t.after(h.dispose);
  const mods = h.load<typeof import('../src/instances/detail/mod-actions')>('instances/detail/mod-actions');
  const bulk = h.load<typeof import('../src/instances/detail/bulk-actions')>('instances/detail/bulk-actions');
  const sent: string[][] = [];
  h.io.post = async ([, path, body]) => {
    assert.equal(path, '/content/install');
    sent.push((body as { selections: ResolutionSelection[] }).selections.map((mod) => mod.version_id ?? ''));
    if (sent.length === 2) throw new Error('Connection lost');
    return { started_install: null, notice: null };
  };
  const versions = Array.from({ length: 85 }, (_, index) => `new-${index}`);
  await mods.applyModUpdates(
    { id: 'instance-a' } as EnrichedInstance,
    versions.map((version) => ({
      canonical_id: `modrinth:${version}`,
      kind: 'mod',
      current_version_id: 'old',
      latest_version_id: version,
      latest_channel: 'release',
      latest_version_number: 'new',
    })),
  );
  assert.deepEqual(structuredClone(sent), [versions.slice(0, 40), versions.slice(40, 80)]);
  const state = bulk.resourceMutationState('instance-a');
  assert.ok(state.status === 'error');
  assert.match(state.error, /Queued 40 of 85 updates\. .*Connection lost/);
});

function toggleFile(check: ViewNode): void {
  (check.props.onToggle as (event: { stopPropagation(): void }) => void)({ stopPropagation() {} });
}

function nodes(value: unknown): ViewNode[] {
  if (Array.isArray(value)) return value.flatMap(nodes);
  if (!value || typeof value !== 'object') return [];
  const node = value as ViewNode;
  return [node, ...nodes(node.props.children)];
}

function text(value: unknown): string {
  if (Array.isArray(value)) return value.map(text).join(' ');
  if (value == null || typeof value === 'boolean') return '';
  if (typeof value !== 'object') return String(value);
  return text((value as ViewNode).props.children);
}

function addButton(tree: unknown): ViewNode {
  const button = nodes(tree).find((node) => node.type === 'Button' && /Add selected/.test(text(node)));
  assert.ok(button);
  return button;
}

function checks(tree: unknown): ViewNode[] {
  return nodes(tree).filter((node) => node.type === 'SelectionCheckbox');
}

test('pack revision refresh preserves customized choices and excludes newly available files', async (t) => {
  const h = harness();
  t.after(h.dispose);
  await h.settle();
  toggleFile(checks(h.render())[1]);
  h.io.plan = async () => plan(['a', 'b', 'c']);
  h.activity.markContentChanged();
  const tree = await h.settle();
  assert.deepEqual(
    checks(tree).map((node) => node.props.selected),
    [true, false, false],
  );
  assert.equal(addButton(tree).props.disabled, false);
});

test('pack submission captures the selected files and closes once after its acknowledgement', async (t) => {
  const h = harness();
  t.after(h.dispose);
  await h.settle();
  toggleFile(checks(h.render())[1]);
  const admission = deferred<unknown>();
  h.io.post = () => admission.promise;
  const click = addButton(h.render()).props.onClick as () => void;
  click();
  click();
  toggleFile(checks(h.render())[1]);
  assert.deepEqual(
    h.calls.filter(([method]) => method === 'POST'),
    [
      [
        'POST',
        '/content/modpack/install',
        {
          instance_id: 'instance-a',
          canonical_id: 'modrinth:pack',
          version_id: 'pack-version',
          selected_file_ids: ['a'],
          include_overrides: false,
        },
      ],
    ],
  );
  admission.resolve({ started_install: null, notice: null });
  await h.settle();
  assert.equal(h.closed(), 1);
});

test('late pack reads and submission completion cannot affect a changed target incarnation', async (t) => {
  const h = harness();
  t.after(h.dispose);
  await h.settle();
  const oldRead = deferred<unknown>();
  const admission = deferred<unknown>();
  h.io.post = () => admission.promise;
  (addButton(h.render()).props.onClick as () => void)();
  h.io.plan = () => oldRead.promise;
  h.render({ instanceId: 'instance-b' });
  await h.settle();
  h.io.plan = async () => plan(['fresh']);
  h.render({ instanceId: 'instance-a' });
  await h.settle();
  oldRead.resolve(plan(['stale']));
  admission.resolve({ started_install: null, notice: null });
  const tree = await h.settle();
  assert.equal(h.closed(), 0);
  assert.match(text(tree), /fresh/);
  assert.doesNotMatch(text(tree), /stale/);
  assert.equal(h.calls.filter(([method]) => method === 'POST').length, 1);
});
