import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, extname, posix, relative, resolve } from 'node:path';
import vm from 'node:vm';

export const frontend = process.cwd();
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

/** Runs source modules with what they import. Only what `stubs` names is replaced, keyed as in `loadSource`. */
export function sourceGraph(stubs: Record<string, unknown>): <T>(path: string) => T {
  const modules = new Map<string, { exports: unknown }>();
  const context = vm.createContext({ Error, URLSearchParams, structuredClone, setTimeout, clearTimeout });
  return function load<T>(path: string): T {
    if (path in stubs) return stubs[path] as T;
    const existing = modules.get(path);
    if (existing) return existing.exports as T;
    const file = resolve(sourceRoot, path);
    const filename = existsSync(`${file}.ts`) ? `${file}.ts` : `${file}.tsx`;
    const module = { exports: {} };
    modules.set(path, module);
    const require = (id: string): unknown => load(id.startsWith('.') ? sourceKey(resolve(dirname(filename), id)) : id);
    vm.runInContext(`(function(require, module, exports) {${commonJs(filename)}\n})`, context, { filename })(
      require,
      module,
      module.exports,
    );
    return module.exports as T;
  };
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

/** Enough of Preact's hooks to render one component by hand: `begin`, call it, `flush` its effects. */
export function fakeHooks() {
  let cursor = 0;
  let changed = false;
  const values: unknown[] = [];
  const effects = new Map<number, { dependencies: unknown[]; cleanup?: () => void }>();
  let pending: Array<() => void> = [];
  return {
    begin() {
      cursor = 0;
      changed = false;
    },
    /** Whether the state changed since `begin`. */
    flush(): boolean {
      const callbacks = pending;
      pending = [];
      for (const callback of callbacks) callback();
      return changed;
    },
    useRef<T>(initial: T) {
      const index = cursor++;
      values[index] ??= { current: initial };
      return values[index] as { current: T };
    },
    useState<T>(initial: T | (() => T)): [T, (next: T | ((previous: T) => T)) => void] {
      const index = cursor++;
      if (!(index in values)) values[index] = typeof initial === 'function' ? (initial as () => T)() : initial;
      return [
        values[index] as T,
        (next) => {
          const value = typeof next === 'function' ? (next as (previous: T) => T)(values[index] as T) : next;
          changed ||= !Object.is(values[index], value);
          values[index] = value;
        },
      ];
    },
    useMemo<T>(compute: () => T) {
      return compute();
    },
    useCallback<T>(callback: T) {
      return callback;
    },
    unmount() {
      for (const effect of effects.values()) effect.cleanup?.();
      effects.clear();
      values.length = 0;
      pending = [];
    },
    useEffect(run: () => void | (() => void), dependencies: unknown[]) {
      const index = cursor++;
      const previous = effects.get(index);
      if (
        previous &&
        dependencies.length === previous.dependencies.length &&
        dependencies.every((value, offset) => Object.is(value, previous.dependencies[offset]))
      )
        return;
      pending.push(() => {
        previous?.cleanup?.();
        effects.set(index, { dependencies, cleanup: run() || undefined });
      });
    },
  };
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
