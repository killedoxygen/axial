// The real Axial window: WebView2 through its debugging port, WebKitGTK through its driver.
import { spawn } from 'node:child_process';
import { existsSync, openSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
export { wait };
export const win = process.platform === 'win32', OUT = process.env.OUT;
// UI_NAME and UI_PORT keep the windows of several programs apart; UI_CDP is for programs that carry Chromium.
const NAME = process.env.UI_NAME ?? 'axial', PORT = Number(process.env.UI_PORT ?? 9333), DRIVER = `http://127.0.0.1:${PORT + 1000}`;
const chromium = win || !!process.env.UI_CDP;
const memo = join(tmpdir(), NAME + '-window.json');
const quiet = { ...process.env, RUST_LOG: process.env.RUST_LOG ?? 'info', NO_COLOR: '1' };
export const appLog = join(tmpdir(), NAME + '-app.log');
async function wire(method, path, body) {
  const r = await fetch(DRIVER + path, { method, headers: { 'Content-Type': 'application/json' }, body: body === undefined ? undefined : JSON.stringify(body) });
  const { value } = await r.json();
  if (value?.error) throw Error(`${value.error}: ${value.message}`.slice(0, 300));
  return value;
}
/** Starts the program like a double click does, with a way to look at its page. */
export async function start(program, extra = {}, args = []) {
  const env = { ...quiet, ...extra };
  if (chromium) {
    env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = `--remote-debugging-port=${PORT}`;
    const log = openSync(appLog, 'a');
    const child = spawn(program, args, { env, detached: true, stdio: ['ignore', log, log] });
    writeFileSync(memo, JSON.stringify({ pid: child.pid })); child.unref();
    return child.pid;
  }
  const log = openSync(appLog, 'a');
  const driver = spawn('WebKitWebDriver', [`--port=${PORT + 1000}`], { env: { ...env, TAURI_AUTOMATION: 'true', TAURI_WEBVIEW_AUTOMATION: 'true' }, detached: true, stdio: ['ignore', log, log] });
  driver.unref(); for (let n = 0; n < 150; n++) { await wait(400); if (await fetch(DRIVER + '/status').then(() => true, () => false)) break; }
  globalThis.openedAt = Date.now();
  const value = await wire('POST', '/session', { capabilities: { alwaysMatch: { 'webkitgtk:browserOptions': { binary: program, args } } } });
  writeFileSync(memo, JSON.stringify({ session: value.sessionId, driver: driver.pid }));
  return driver.pid;
}
export async function connect(limit = 60000) {
  const { session } = existsSync(memo) ? JSON.parse(readFileSync(memo, 'utf8')) : {};
  if (!chromium && process.env.LAB_CSS) await driven(`/session/${session}`).run(`(()=>{const s=document.createElement('style');s.textContent=${JSON.stringify(process.env.LAB_CSS)};document.head.append(s);return 1})()`);
  return chromium ? cdp(limit) : { ...page(driven(`/session/${session}`)), session };
}
function driven(base) {
  return {
    run: (js) => wire('POST', `${base}/execute/async`, { script: `const done=arguments[arguments.length-1];(async()=>(${js}))().then(v=>done({v}),e=>done({e:String(e&&e.message||e)}))`, args: [] }).then(({ v, e }) => { if (e) throw Error(e); return v; }),
    shot: () => wire('GET', `${base}/screenshot`),
    mouse: async (x, y, { double, right, down = true } = {}) => {
      const press = [{ type: 'pointerDown', button: right ? 2 : 0 }, { type: 'pause', duration: 60 }, { type: 'pointerUp', button: right ? 2 : 0 }];
      await wire('POST', `${base}/actions`, { actions: [{ type: 'pointer', id: 'm', parameters: { pointerType: 'mouse' }, actions: [{ type: 'pointerMove', duration: 80, x: Math.round(x), y: Math.round(y) }, ...(down ? press : []), ...(double ? press : [])] }] });
    },
    keys: async (list) => {
      const map = { Enter: '\uE007', Tab: '\uE004', Escape: '\uE00C', Backspace: '\uE003', ArrowDown: '\uE015', ArrowUp: '\uE013', ArrowLeft: '\uE012', ArrowRight: '\uE014' };
      const actions = list.flatMap((k) => [{ type: 'keyDown', value: map[k] ?? k }, { type: 'keyUp', value: map[k] ?? k }]);
      await wire('POST', `${base}/actions`, { actions: [{ type: 'key', id: 'k', actions }] });
    },
    end: () => wire('DELETE', base),
  };
}
async function cdp(limit) {
  let target, last;
  for (const t0 = Date.now(); !target && Date.now() - t0 < limit; ) {
    try { target = (await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json()).find((t) => t.type === 'page' && t.url.includes(process.env.UI_PAGE ?? '')); } catch (e) { last = e; }
    if (!target) await wait(300);
  }
  if (!target) throw Error('no window: ' + (last?.cause?.code ?? last));
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((ok, no) => { socket.onopen = ok; socket.onerror = () => no(Error('socket')); });
  let id = 0; const waiting = new Map(), errors = [];
  socket.onmessage = ({ data }) => { const m = JSON.parse(data); if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description?.slice(0, 300) ?? 'exception'); if (m.method === 'Log.entryAdded' && m.params.entry.level === 'error') errors.push(m.params.entry.text.slice(0, 200)); waiting.get(m.id)?.(m); waiting.delete(m.id); };
  const call = (method, params = {}) => new Promise((ok, no) => { waiting.set(++id, (m) => (m.error ? no(Error(method + ' ' + m.error.message)) : ok(m.result))); socket.send(JSON.stringify({ id, method, params })); });
  await call('Runtime.enable'); await call('Log.enable').catch(() => 0);
  const mouse = async (x, y, { double, right, down = true } = {}) => {
    await call('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    const button = right ? 'right' : 'left';
    for (const clickCount of !down ? [] : double ? [1, 2] : [1]) for (const type of ['mousePressed', 'mouseReleased']) await call('Input.dispatchMouseEvent', { type, x, y, button, clickCount });
  };
  return { ...page({
    run: async (js) => { const { result, exceptionDetails } = await call('Runtime.evaluate', { expression: `(async()=>(${js}))()`, awaitPromise: true, returnByValue: true }); if (exceptionDetails) throw Error(exceptionDetails.exception?.description?.slice(0, 300) ?? 'page error'); return result.value; },
    shot: async () => (await call('Page.captureScreenshot', { format: 'png' })).data,
    mouse,
    keys: async (list) => { const codes = { Enter: 13, Tab: 9, Escape: 27, Backspace: 8, ArrowDown: 40, ArrowUp: 38, ArrowLeft: 37, ArrowRight: 39 };
      for (const k of list) if (codes[k]) for (const type of ['keyDown', 'keyUp']) await call('Input.dispatchKeyEvent', { type, key: k, code: k, windowsVirtualKeyCode: codes[k], ...(k === 'Enter' && type === 'keyDown' ? { text: '\r' } : {}) }); else if (k.length === 1) for (const type of ['keyDown', 'keyUp']) await call('Input.dispatchKeyEvent', { type, key: k, windowsVirtualKeyCode: /[a-z0-9]/i.test(k) ? k.toUpperCase().charCodeAt(0) : k === '.' ? 190 : 0, ...(type === 'keyDown' ? { text: k } : {}) }); else await call('Input.insertText', { text: k }); },
    end: async () => socket.close(),
  }), errors, call };
}
const FIND = `(want, nth) => {
  const seen = (e) => { const r = e.getBoundingClientRect(), s = getComputedStyle(e); return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none'; };
  const flat = (t) => (t ?? '').replace(/\\s+/g, ' ').trim();
  const name = (e) => flat(e.getAttribute('aria-label') || e.innerText || e.title || e.placeholder);
  let found;
  if (want.startsWith('css:')) found = [...document.querySelectorAll(want.slice(4))].filter(seen);
  else {
    const all = [...document.querySelectorAll('button,a,input,textarea,select,label,summary,[role],[tabindex]')].filter(seen);
    for (const fits of [(n) => n === want, (n) => n.toLowerCase() === want.toLowerCase(), (n) => n.startsWith(want), (n) => n.includes(want)]) { found = all.filter((e) => fits(name(e))); if (found.length) break; }
    if (!found.length) found = [...document.querySelectorAll('body *')].filter((e) => seen(e) && !e.children.length && flat(e.textContent) === want);
  }
  const e = found[nth]; if (!e) return { missing: true, near: [...document.querySelectorAll('button,a,[role]')].filter(seen).map(name).filter(Boolean).slice(0, 60) };
  e.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
  const r = e.getBoundingClientRect(), x = r.left + r.width / 2, y = r.top + r.height / 2, top = document.elementFromPoint(x, y);
  return { x, y, name: name(e).slice(0, 80), disabled: !!e.disabled || e.getAttribute('aria-disabled') === 'true', covered: top && !e.contains(top) && !top.contains(e) ? (top.className?.toString() || top.tagName).slice(0, 80) : null };
}`;
function page(w) {
  const self = {
    ...w,
    find: (want, nth = 0) => w.run(`(${FIND})(${JSON.stringify(want)}, ${nth})`),
    async click(want, { nth = 0, limit = 8000, ...how } = {}) {
      let at; for (const t0 = Date.now(); ; ) { at = await self.find(want, nth); if ((!at.missing && !at.disabled) || Date.now() - t0 > limit) break; await wait(200); }
      if (at.missing) throw Error(`not on the page: ${want}\nthere is: ${at.near.join(' | ')}`);
      if (at.disabled) throw Error(`disabled: ${want}`);
      if (at.covered) console.log(`  (${want} is covered by ${at.covered})`);
      await wait(120); at = await self.find(want, nth); await w.mouse(at.x, at.y, how); console.log('  click', at.name || want);
      await wait(250);
    },
    type: (text) => w.keys([text].flatMap((t) => (chromium && t.length > 12 ? [t] : [...t]))),
    key: (...list) => w.keys(list),
    text: async (css = 'body') => w.run(`(document.querySelector(${JSON.stringify(css)})?.innerText ?? '(none)').replace(/\\n\\s*\\n+/g,'\\n')`),
    async until(re, limit = 60000, css) { let t; for (const t0 = Date.now(); Date.now() - t0 < limit; await wait(250)) { t = await self.text(css).catch((e) => 'ERR ' + e.message); if (re.test(t)) return Date.now() - t0; } throw Error(`${re} did not show in ${limit / 1000} s; page:\n${t.slice(0, 1500)}`); },
    async pic(name) { const b = Buffer.from(await w.shot(), 'base64'); writeFileSync(join(OUT, name + '.png'), b); },
    /** Since the cleanup these states are not asked for: one stream tells each of them whole, whenever it changes. */
    async told(path, base_url, capability) {
      if (!self.state) { const state = (self.state = {}); (async () => { try { const r = await fetch(`${base_url}/api/v1/events`, { headers: { 'X-Axial-Capability': capability, Accept: 'text/event-stream', Origin: win ? 'http://tauri.localhost' : 'tauri://localhost' } }); if (!r.ok) throw Error('events ' + r.status); let rest = ''; const read = new TextDecoder(); for await (const part of r.body) { rest += read.decode(part, { stream: true }); const all = rest.split(/\r?\n\r?\n/); rest = all.pop(); for (const one of all) { const data = one.split(/\r?\n/).filter((l) => l.startsWith('data:')).map((l) => l.slice(5)).join('\n'); if (data) { const c = JSON.parse(data); state[c.part] = c.value; } } } state.over = 'the stream ended'; } catch (e) { state.over = e.message; } self.state = null; self.over = state.over; })(); }
      const s = self.state, part = path === 'install/queue' ? 'installs' : path === 'launch/sessions' ? 'sessions' : 'library'; for (const t0 = Date.now(); !(part in s); await wait(50)) if (s.over || Date.now() - t0 > 15000) throw Error(`${path}: ${s.over ?? 'nothing told'}`);
      if (part === 'installs') return s.installs; if (part === 'sessions') return { sessions: s.sessions }; if (path === 'versions') return []; if (path === 'instances') return { instances: s.library.instances }; const one = s.library.instances.find((i) => i.id === path.split('/')[1]); if (!one) throw Error(`GET ${path} 404`); return one;
    },
    /** The app's own API, with the page's own right to use it. */
    async api(path, method = 'GET', body) {
      const { base_url, capability } = (self.right ??= await w.run(`window.__TAURI__.core.invoke('api_transport_bootstrap')`));
      const r = await fetch(`${base_url}/api/v1/${path}`, { method, headers: { 'X-Axial-Capability': capability, 'Content-Type': 'application/json', Origin: win ? 'http://tauri.localhost' : 'tauri://localhost' }, body: body === undefined ? undefined : JSON.stringify(body) });
      const d = r.headers.get('content-type')?.includes('json') ? await r.json() : await r.text();
      if (method === 'GET' && [404, 405].includes(r.status) && /^(install\/queue|instances(\/[^/]+)?|launch\/sessions|versions)$/.test(path)) return self.told(path, base_url, capability);
      if (!r.ok) throw Error(`${method} ${path} ${r.status} ${JSON.stringify(d).slice(0, 400)}`);
      return d;
    },
  };
  return self;
}
export const profile = process.env.AXIAL_PROFILE ?? (win ? join(process.env.LOCALAPPDATA, 'com.killedoxygen.axial') : join(process.env.XDG_DATA_HOME ?? join(homedir(), '.local/share'), 'com.killedoxygen.axial'));
