import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { basename, resolve } from 'node:path';
import { test } from 'node:test';
import vm from 'node:vm';

const frontend = basename(process.cwd()) === 'frontend' ? process.cwd() : resolve(process.cwd(), 'frontend');
const source = await readFile(resolve(frontend, 'src/app/error-reporting.ts'), 'utf8');
const executable = stripTypeScriptTypes(source)
  .replace("import { request } from '../platform/transport';", '')
  .replace("import { config } from '../settings/state';", '')
  .replace(/export function /g, 'function ');

/**
 * @typedef {[method: string, path: string, payload: { kind: 'error' | 'unhandledrejection' | 'render', name: string, message: string }]} ReportCall
 * @typedef {(event: { reason: unknown }) => void} RejectionHandler
 * @typedef {(message: string, source: string, lineno: number, colno: number, error: unknown) => boolean | void} ErrorHandler
 */
/** @param {boolean | null} [consent] @param {(...args: ReportCall) => Promise<void>} [send] */
function reporter(consent = true, send = async () => {}) {
  /** @type {ReportCall[]} */
  const calls = [];
  /** @type {Map<string, RejectionHandler>} */
  const events = new Map();
  const settings = { value: consent === null ? null : { telemetry_enabled: consent } };
  /** @type {{ onerror: ErrorHandler | null, addEventListener: (name: string, callback: RejectionHandler) => void }} */
  const window = { onerror: null, addEventListener: (name, callback) => events.set(name, callback) };
  const context = vm.createContext({
    window,
    config: { peek: () => settings.value },
    /** @param {ReportCall} args */
    request: (...args) => {
      calls.push(args);
      return send(...args);
    },
    Error,
    TypeError,
    ReferenceError,
    RangeError,
    SyntaxError,
    URIError,
    EvalError,
  });
  vm.runInContext(`${executable}\nglobalThis.reporter = { initErrorReporting, reportRenderError };`, context);
  /** @type {typeof import('../src/app/error-reporting')} */
  const exported = context.reporter;
  return { ...exported, calls, events, window, settings };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

test('unknown or disabled consent suppresses reports without examining thrown values', async () => {
  let reads = 0;
  const source = new Proxy(
    {},
    {
      getPrototypeOf() {
        reads += 1;
        throw new Error('private');
      },
    },
  );
  for (const enabled of [null, false]) {
    const app = reporter(enabled);
    app.initErrorReporting();
    app.reportRenderError(source);
    assert.ok(app.window.onerror);
    app.window.onerror('token=private', '/Users/private/file.ts', 4, 8, source);
    const onRejection = app.events.get('unhandledrejection');
    assert.ok(onRejection);
    onRejection({ reason: source });
    await settle();
    assert.equal(app.calls.length, 0);
  }
  assert.equal(reads, 0);
});

test('frontend payload contains only closed class, kind and fixed summary', async () => {
  const app = reporter();
  const error = new TypeError('/Users/alice/token=canary user@example.com');
  Object.defineProperty(error, 'message', {
    get() {
      throw new Error('message was read');
    },
  });
  Object.defineProperty(error, 'stack', {
    get() {
      throw new Error('stack was read');
    },
  });
  Object.defineProperty(error, 'constructor', {
    get() {
      throw new Error('constructor was read');
    },
  });
  app.reportRenderError(error);
  await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(app.calls)), [
    ['POST', '/telemetry/frontend-error', { kind: 'render', name: 'TypeError', message: 'Render failed.' }],
  ]);
});

test('deduplication and five-report session cap bound the error storm', async () => {
  const app = reporter();
  app.reportRenderError(new Error('first'));
  await settle();
  app.reportRenderError(new Error('different private message'));
  await settle();
  assert.equal(app.calls.length, 1);
  for (const ErrorType of [TypeError, RangeError, SyntaxError, URIError, ReferenceError, EvalError]) {
    app.reportRenderError(new ErrorType('private'));
    await settle();
  }
  assert.equal(app.calls.length, 5);
});
