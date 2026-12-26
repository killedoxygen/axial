// Mods are changed and Axial is ended in the middle of it, at moments that the files themselves show.
import fs from 'node:fs';
import { execSync, spawn } from 'node:child_process';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
import * as k from './pack.mjs';
import * as m from './keep.mjs';
const PRE = '.axial-content-', LIST = 'axial.content.json', db = join(ui.profile, 'metadata.sqlite'), store = join(process.env.RUNNER_TEMP, 'mods-state');
const names = (d) => { try { return fs.readdirSync(d); } catch { return null; } };
export const left = (i) => names(g.folder(i)).filter((f) => f.startsWith(PRE));
export const all = (i) => k.list(g.folder(i), /^(logs|crash-reports|saves|screenshots|config|\.|options|axial\.content)/);
const list = (i) => k.hash(join(g.folder(i), LIST));
export const toasts = (p) => p.run(`[...document.querySelectorAll('.cp-toast,[role=alert],.cp-notice')].filter(e=>e.offsetWidth).map(e=>e.innerText.replace(/\\s*\\n\\s*/g,' / ')).filter((t,i,a)=>t&&a.indexOf(t)===i).join(' || ')`).catch((e) => e.message);
/** How far the change is: files that wait, that are ready, that were moved away. -1: no such folder. `list`: the new list has not moved yet, so the change is not complete. */
export function state(i) {
  const d = left(i)[0]; if (!d) return { folder: false, loading: -1, ready: -1, list: false, old: -1 }; const at = join(g.folder(i), d);
  const deep = (x) => { let n = 0; for (const e of fs.readdirSync(x, { withFileTypes: true })) n += e.isDirectory() ? deep(join(x, e.name)) : 1; return n; }; const count = (x) => { try { return deep(join(at, x)); } catch { return -1; } };
  const loading = count('loading'), ready = names(join(at, 'new')); return { folder: true, loading, ready: ready ? ready.filter((x) => x !== 'list').length : -1, list: !!ready?.includes('list'), old: count('old') };
}
const pid = () => +(ui.win ? execSync('tasklist /FI "IMAGENAME eq axial-desktop.exe" /FO CSV /NH').toString().split(',')[1]?.replace(/"/g, '') : execSync('pgrep -x axial-desktop | tail -1').toString());
export async function keep() { for (let t = 0; t < 4; t++) { st.kill(); await ui.wait(2000); if (!fs.existsSync(db + '-journal')) break; await st.open(15000); } }
export function save(i, name) { const to = join(store, name); fs.rmSync(to, { recursive: true, force: true }); fs.cpSync(g.folder(i), join(to, 'files'), { recursive: true, preserveTimestamps: true }); fs.copyFileSync(db, join(to, 'db')); console.log('kept', name, Object.keys(all(i)).length, 'files; mods', names(join(g.folder(i), 'mods')).length); }
export function restore(i, name) { for (const f of names(ui.profile)) if (/^metadata/.test(f)) fs.rmSync(join(ui.profile, f), { force: true, maxRetries: 10, retryDelay: 300 }); fs.rmSync(g.folder(i), { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); fs.cpSync(join(store, name, 'files'), g.folder(i), { recursive: true, preserveTimestamps: true }); fs.copyFileSync(join(store, name, 'db'), db); }
/** Compares the files with those before and after the change. */
export function compare(i, before, after) {
  const now = all(i), a = k.diff(before.files, now), b = k.diff(after.files, now), l = list(i);
  return `${!a.length ? 'as before' : !b.length ? 'all changed' : `MIXED: ${a.length} differ from before, ${b.length} from after, e.g. ${b.slice(0, 3).join('; ')}`}, list ${l === before.list ? 'as before' : l === 'missing' ? 'MISSING' : 'changed'}, folders left: ${left(i).length}`;
}
export const snap = (i) => ({ files: all(i), list: list(i) });
/** Presses, waits for the moment without giving way to anything else, and ends Axial at once. */
export async function cut(label, i, from, before, after, start, when, { again } = {}) {
  st.kill(); await ui.wait(1500); restore(i, from); let p = await st.open(5000); const x = pid(); await start(p); let s, hit = false; const t = Date.now();
  while (Date.now() - t < 60000) { s = state(i); if (when(s)) { process.kill(x, 'SIGKILL'); hit = true; break; } if (Date.now() - t > 400 && !s.folder) await ui.wait(1); else if (s.ready < 0) await ui.wait(1); }
  if (!hit) console.log('  the moment never came; last', JSON.stringify(s)); await ui.wait(300); st.kill(); await ui.wait(1200); const dead = state(i), then = compare(i, before, after);
  if (again) { const opening = st.open(100).catch(() => 0); const t = Date.now(); let y = 0; while (Date.now() - t < 20000) { if (!y) { try { y = pid(); } catch {} } if (y && again(state(i), dead)) { process.kill(y, 'SIGKILL'); st.kill(); console.log('  ended again while it put things in order:', JSON.stringify(state(i))); break; } if (!y) await ui.wait(20); } await Promise.race([opening, ui.wait(8000)]); st.kill(); await ui.wait(1500); }
  p = await st.open(3000); const first = compare(i, before, after), said = await toasts(p); await p.pic(label + '-again').catch(() => {}); const q = await g.queue(p, 200).catch((e) => ({ e: e.message })); await ui.wait(3000); const end = compare(i, before, after);
  const bad = /MIXED|MISSING/.test(first + end) || !/left: 0/.test(end) || /as before.*list changed|all changed.*list as before/.test(end);
  console.log(`${bad ? '!!' : 'ok'} ${label}: ended at ${JSON.stringify(dead)} [${then}] → next start [${first}] → later [${end}]; notices "${said}"; queue ${JSON.stringify(q.failures ?? q).slice(0, 200)}; ${await st.states(p)}`); return p;
}
/** Another program holds a file open the way most programs on Windows do: others may read it, nobody may move it. */
export async function hold(file) { const c = spawn('python', ['-c', 'import sys,time\nf=open(sys.argv[1],"rb"); print("open",flush=True); time.sleep(600)', file], { stdio: ['ignore', 'pipe', 'inherit'] }); await new Promise((r) => c.stdout.once('data', r)); return () => c.kill(); }
export const menu = async (p, name, item) => { await p.run(`(()=>{[...document.querySelectorAll('.cp-entry')].find(e=>e.innerText.trim().startsWith(${JSON.stringify(name)}))?.scrollIntoView({block:'center'});return 1})()`); await ui.wait(900); await p.run(`(()=>{const r=[...document.querySelectorAll('.cp-entry')].find(e=>e.innerText.trim().startsWith(${JSON.stringify(name)}));const b=r.getBoundingClientRect();r.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:b.x+200,clientY:b.y+10}));return 1})()`); await ui.wait(700); const ok = await p.run(`(()=>{document.querySelectorAll('[data-lab]').forEach(e=>e.removeAttribute('data-lab'));const b=[...document.querySelectorAll('[role=menuitem],.cp-menu button,.cp-context button')].find(e=>e.offsetWidth&&e.innerText.trim()===${JSON.stringify(item)});if(!b)return false;b.setAttribute('data-lab','item');return true})()`); if (!ok) throw Error('no such item in the menu: ' + item); await p.click('css:[data-lab=item]'); };
