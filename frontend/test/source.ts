import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { basename, dirname, extname, posix, relative, resolve } from 'node:path';
import vm from 'node:vm';

export const frontend = basename(process.cwd()) === 'frontend' ? process.cwd() : resolve(process.cwd(), 'frontend');
export const requireDependency = createRequire(resolve(frontend, 'package.json'));
const { transformSync }: typeof import('esbuild') = requireDependency('esbuild');
const sourceRoot = resolve(frontend, 'src');

/** One source file as CommonJS, for a test that runs it with its own `require`. */
export function commonJs(filename: string): string {
  return transformSync(readFileSync(filename, 'utf8'), {
    loader: extname(filename).slice(1) as 'ts' | 'tsx',
    format: 'cjs',
    target: 'es2022',
    supported: { 'dynamic-import': false },
    jsx: 'automatic',
    jsxImportSource: 'preact',
  }).code;
}

/**
 * Runs one source module with its imports replaced. Relative imports are keyed by their path under
 * `src` without an extension (`app/toast`, `install/queue`). Packages are keyed by name and load
 * for real unless stubbed. A missing stub is an error.
 */
export function loadSource<T>(
  path: string,
  stubs: Record<string, unknown> = {},
  globals: Record<string, unknown> = {},
): T {
  const filename = resolve(sourceRoot, path);
  const module = { exports: {} };
  const require = (id: string): unknown => {
    const key = id.startsWith('.') ? sourceKey(resolve(dirname(filename), id)) : id;
    if (Object.prototype.hasOwnProperty.call(stubs, key)) return stubs[key];
    if (!id.startsWith('.')) return requireDependency(id);
    throw new Error(`Unreviewed dependency of ${path}: ${key}`);
  };
  vm.runInNewContext(
    commonJs(filename),
    {
      module,
      require,
      console,
      Error,
      TypeError,
      Promise,
      URL,
      URLSearchParams,
      structuredClone,
      setTimeout,
      clearTimeout,
      queueMicrotask,
      __AXIAL_MOCK_API__: false,
      ...globals,
    },
    { filename },
  );
  return module.exports as T;
}

export const pageParts = loadSource<typeof import('../src/ui/Page')>('ui/Page.tsx', {
  'ui/cn': loadSource('ui/cn.ts'),
  'ui/OwnName': { OwnName: 'OwnName' },
});

/** Everything a node shows: a part of a page has more places than its children. */
export function shown({ title, facts, beside, tools, actions, children }: Record<string, unknown>): unknown[] {
  return [title, facts, beside, tools, actions, children];
}

function sourceKey(file: string): string {
  return relative(sourceRoot, file)
    .split(/[\\/]/)
    .join(posix.sep)
    .replace(/\.(tsx?|mjs|js)$/, '');
}

export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });
  return { promise, resolve, reject };
}

/** A request that the test answers. */
export type Call = (method: string, path: string, body?: unknown) => Promise<unknown>;

export function isApiError(error: unknown): error is Error & { status: number; payload?: unknown } {
  return (
    error instanceof Error && error.name === 'ApiError' && typeof (error as { status?: unknown }).status === 'number'
  );
}

/** Loads a feature's `api.ts` over a fake transport. */
export function apiModule<T>(path: string, call: Call): T {
  return loadSource<T>(path, {
    'platform/transport': {
      request: call,
      send: (method: string, target: string, body: unknown) => call(method, target, body),
      apiResourceUrl: (target: string) => `/api/v1${target}`,
      isApiError,
    },
  });
}

export function launchActions(
  activeDownload: { value: unknown } = { value: null },
): typeof import('../src/launch/action') {
  return loadSource('launch/action.ts', { 'install/queue': { activeDownload } });
}
