// One round through everything a player does. Every step goes on after a failure and keeps a picture of it.
import fs from 'node:fs';
import { execSync, spawn } from 'node:child_process';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
import * as m from './keep.mjs';
import * as c from './change.mjs';
import * as f from './fresh.mjs';
export let p; let n = 0, now = '';
export const tag = (s) => `${String(++n).padStart(2, '0')}-${s.replace(/\W+/g, '-')}`;
export const pic = async (s) => { const t = tag(s); await p?.pic(t).catch(() => {}); return t; };
export const screen = (s) => { try { g.desk('shot', join(ui.OUT, tag(s) + '.png')); } catch (e) { console.log('no picture of the screen', e.message.slice(0, 80)); } };
export const page = async (len = 420) => ((await p.run(`(document.querySelector('[role=dialog]:not([aria-hidden=true])')??document.querySelector('.cp-view')??document.body).innerText`).catch((e) => e.message)) ?? '').replace(/\s*\n\s*/g, ' / ').slice(0, len);
export const say = async (len) => console.log('   page:', await page(len), '| notices:', await c.toasts(p));
export const use = (x) => (p = x);
export async function reopen(ms = 5000) { st.kill(); await ui.wait(2500); p = await st.open(ms); return p; }
export async function step(name, fn) { now = name; console.log(`\n==== ${name}`); const t = Date.now(); try { const r = await fn(); console.log(`-- ok ${((Date.now() - t) / 1000).toFixed(0)} s`); return r ?? true; } catch (e) { console.log(`!! ${name}: ${e.message.slice(0, 500)}`); await pic('failed ' + name); screen('failed ' + name); if (/session|crash|parse script|no window|socket|fetch failed/i.test(e.message)) { console.log('!! the window is gone; opening Axial again'); await reopen().catch((x) => console.log('!!', x.message.slice(0, 200))); } else if (p) { await p.key('Escape').catch(() => {}); await ui.wait(400); await p.key('Escape').catch(() => {}); } return null; } }
/** Brings the game or Axial to the front, as a click on it would. */
export async function front(what = 'game') { const l = g.desk('windows').split('\n').find((l) => what === 'game' ? (ui.win ? /GLFW30|SDL_app|LWJGL|SunAwtFrame/.test(l) : /Minecraft/.test(l)) : (ui.win ? /\| Axial\r?$/ : / Axial$/).test(l)); if (!l) return false; g.desk('front', l.trim().split(' ')[0]); await ui.wait(900); return true; }
/** Presses Launch, waits for the title screen, enters a new world if asked, and stops or quits the game. */
export async function play(name, { world, single = 116, end = 'stop', limit = 260, after = 3 } = {}) {
  let i = await g.ready(p, name, 120); m.known(i); await m.go(p, name); await ui.wait(800); const seen = await g.press(p, i, tag('title ' + name), { click: 'Launch', after, limit });
  if (after > 10) { console.log('   game in front', await front()); screen('game ' + name); }
  if (!seen) { await pic('no title ' + name); await say(700); }
  if (world && seen) { await m.inGame((w, h) => [w / 2, h / 4 + single - (ui.win ? 0 : 20)]); await ui.wait(4500); screen('worlds ' + name); const t = Date.now(); await m.inGame((w, h) => [w / 2 - 158, h - 36]); console.log('   joined the world', await g.said(i, /joined the game/, t - 60000, 120)); await ui.wait(6000); screen('world ' + name); if (typeof world === 'function') await world(i); }
  if (end === 'leave') return i; await p.click('Stop', { limit: 4000 }).catch((e) => console.log('   no Stop:', e.message.slice(0, 120))); console.log('   ready again after', await g.quit(p, i, 90), 's; games', m.games().length); await ui.wait(1200); await say(260); return i;
}
export const make = async (name, loader, version) => { const i = await g.create(p, name, loader, version); await pic('made ' + name); return i; };
/** The first pages: what is on them, then the sign-in window as far as it goes without an account, then offline. */
export async function welcome({ signin = true } = {}) {
  if (fs.existsSync(ui.profile)) fs.renameSync(ui.profile, ui.profile + '.' + Date.now()); p = await st.open(); await pic('welcome'); await say(); await p.click('Continue'); await ui.wait(2500); await pic('who'); await say();
  if (signin) await step('sign-in page', async () => { const before = g.desk('windows'); await p.click('Sign in with Microsoft'); await ui.wait(9000); screen('signin'); const more = g.desk('windows').split('\n').filter((l) => l && !before.includes(l.slice(0, 200))); console.log('   new windows', more.join(' || ')); await pic('while signing in'); await say(); const w = more.find((l) => /icrosoft|ign in|axial/i.test(l)) ?? more[0];
    if (w) { if (ui.win) { execSync(`python -c "import ctypes,sys; ctypes.windll.user32.PostMessageW(int(sys.argv[1]),0x10,0,0)" ${w.split(' ')[0]}`); } else { execSync(`xdotool windowactivate ${w.split(' ')[0]} key alt+F4`); } await ui.wait(4000); } screen('signin closed'); await pic('after signing in'); await say(); });
  if (await p.run(`!document.querySelector('#cp-player-name')`)) await p.click('or play offline', { limit: 3000 }).catch(() => p.click('Play offline', { limit: 3000 }).catch(() => {})); await ui.wait(800);
  await p.click('css:#cp-player-name'); await p.type('LabUser'); await ui.wait(2500); await p.key('Enter'); await ui.wait(5000); await pic('what'); await say();
}
export const names = (i, d = 'mods') => { try { return fs.readdirSync(join(g.folder(i), d)); } catch { return []; } };
export const install = (folder) => { calm(); f.install(folder); };
/** Ends games and file managers left over from the last script of this machine. */
export function calm() { st.kill(); if (!ui.win) try { execSync('pkill -x pcmanfm'); } catch {} for (const j of m.games()) try { process.kill(j.pid, 'SIGKILL'); } catch {} if (ui.win) for (const l of g.desk('windows').split('\n')) if (/CabinetWClass/.test(l)) execSync(`python -c "import ctypes,sys; ctypes.windll.user32.PostMessageW(int(sys.argv[1]),0x10,0,0)" ${l.trim().split(' ')[0]}`); Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 3000); }
export const done = async (limit) => { await ui.wait(1500); const q = await g.queue(p, limit); console.log('   installed', JSON.stringify(q).slice(0, 400)); await ui.wait(1500); return q; };
/** An instance page's Discover, with the search field empty. */
export async function discover(name, tab) { await m.go(p, name); await p.click('Browse Discover', { limit: 3000 }).catch(() => p.click('Add mods')); await ui.wait(2500); if (tab) { await p.click(tab); await ui.wait(1500); } await p.click('Clear search', { limit: 1200 }).catch(() => {}); }
export async function search(words) { await p.click('css:.cp-view input[type=search], .cp-view input'); await p.run(`(()=>{const i=[...document.querySelectorAll('.cp-view input')].find(e=>e.offsetWidth);i.select();return 1})()`); await p.key('Backspace'); await p.type(words); await ui.wait(3500); }
/** A modpack from Discover becomes an instance: Add, Create instance, Create and install. */
export async function pack(words, title, { limit = 900, watch = true } = {}) {
  await p.click('Discover'); await ui.wait(1800); await p.click('Modpacks'); await ui.wait(1500); await p.click('Clear search', { limit: 1200 }).catch(() => {}); await search(words); await pic('found ' + words);
  const found = await p.run(`(()=>{document.querySelectorAll('[data-lab]').forEach(e=>e.removeAttribute('data-lab'));const t=${JSON.stringify(title)};const all=[...document.querySelectorAll('.cp-view button')].filter(b=>b.offsetWidth&&b.innerText.trim().startsWith('Add')&&b.title==='Add to your picks');const row=(b)=>{let e=b;while(e&&e.innerText.trim().length<b.innerText.trim().length+4)e=e.parentElement;return e};const b=all.find(b=>row(b).innerText.trim().split('\\n').some(l=>l.trim()===t));if(!b)return all.map(b=>row(b).innerText.trim().split('\\n')[0]).join(' | ');b.setAttribute('data-lab','add');return 1})()`); if (found !== 1) throw Error('not found: ' + title + '; there is ' + found);
  await p.click('css:[data-lab=add]'); await ui.wait(2500); await pic('picked ' + words); const wait = Date.now(); await p.click('Create instance', { limit: 120000 }); console.log('   Create instance could be pressed after', ((Date.now() - wait) / 1000).toFixed(0), 's'); await ui.wait(3500); await pic('create ' + words); await say(); const t = Date.now(); await p.click('Create and install', { limit: 20000 }); return follow('installing ' + words, t, limit, watch);
}
/** Follows an install as the player reads it. */
export async function follow(what, t = Date.now(), limit = 900, watch = true) {
  let last = '', shots = 0, q, seen = false; const lines = []; await ui.wait(1500); while (Date.now() - t < limit * 1000) { q = await p.api('install/queue'); const l = q.active?.progress?.label ?? ''; if (l && l !== last) { lines.push(`${((Date.now() - t) / 1000).toFixed(0)} s ${l}`); last = l; if (watch && shots++ < 3) await pic(what); } if (q.active || q.items.length) seen = true; else if (Date.now() - t > (seen ? 4000 : 45000)) break; await ui.wait(700); }
  console.log(`   ${what}: ${((Date.now() - t) / 1000).toFixed(0)} s; ${lines.join(' > ')}; failures ${JSON.stringify(q.failures?.map((x) => x.failure_view_model?.summary ?? x.summary))}`); await ui.wait(1500); await pic('after ' + what); return !q.failures?.length;
}
export const latest = async () => (await p.api('instances')).instances.sort((a, b) => String(b.created_at ?? '').localeCompare(String(a.created_at ?? '')))[0];
/** Types a path into the system's own file dialog. */
export async function dialog(path, what) { await ui.wait(3500); if (ui.win) { const l = g.desk('windows').split('\n').find((l) => /#32770 \| (Open|Save As)/.test(l)); console.log('   the system dialog:', l?.trim()); if (l) { g.desk('front', l.trim().split(' ')[0]); await ui.wait(700); } } screen('dialog ' + what); if (!ui.win) { g.desk('key', 'slash'); await ui.wait(700); g.desk('key', 'BackSpace'); } await ui.wait(400); g.desk('type', path); await ui.wait(1200); screen('typed ' + what); g.desk('key', 'Return'); await ui.wait(1500); }
export async function fetchTo(url, to) { const r = await fetch(url, { headers: { 'User-Agent': 'Mozilla/5.0' } }); if (!r.ok) throw Error(url + ' ' + r.status); fs.mkdirSync(join(to, '..'), { recursive: true }); fs.writeFileSync(to, Buffer.from(await r.arrayBuffer())); return fs.statSync(to).size; }
export const ps = (s) => execSync('powershell -NoProfile -Command -', { input: s, stdio: ['pipe', 'pipe', 'pipe'] }).toString().trim();
/** Drags the only file of a folder out of the system's file manager onto a place in Axial's window (in the page's own coordinates). */
export async function drop(folder, name, at, what) {
  const before = new Set(g.desk('windows').split('\n').map((l) => l.split(' ')[0])); let from, w;
  if (ui.win) { execSync(`start "" explorer "${folder}"`, { shell: 'cmd.exe' }); await ui.wait(5000); w = g.desk('windows').split('\n').find((l) => /CabinetWClass/.test(l)); g.desk('place', w.split(' ')[0], 20, 420, 640, 330); await ui.wait(1500);
    const r = ps(`Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes; $w=[Windows.Automation.AutomationElement]::FromHandle([IntPtr]${w.split(' ')[0]}); $c=New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty,[Windows.Automation.ControlType]::ListItem); foreach($e in $w.FindAll('Descendants',$c)){ $b=$e.Current.BoundingRectangle; "$($e.Current.Name)|$([int]$b.X)|$([int]$b.Y)|$([int]$b.Width)|$([int]$b.Height)" }`); console.log('   in the file manager:', r.replace(/\r?\n/g, ' ; ')); const l = r.split(/\r?\n/).find((l) => l.startsWith(name.replace(/\.[^.]*$/, ''))).split('|').map(Number); from = [l[1] + Math.min(30, l[3] / 2), l[2] + l[4] / 2]; }
  else { spawn('pcmanfm', ['--no-desktop', folder], { detached: true, stdio: 'ignore' }).unref(); await ui.wait(3500); w = g.desk('windows').split('\n').find((l) => l && !before.has(l.split(' ')[0]) && !/^\S+ +X=0 Y=0 WIDTH=1 /.test(l)); console.log('   file manager', w); g.desk('place', w.split(' ')[0], 760, 520, 640, 330); await ui.wait(1500); from = [962, 640]; }
  const a = await target(at); screen('drag ' + what); g.desk('drag', Math.round(from[0]), Math.round(from[1]), a[0], a[1], join(ui.OUT, tag('over ' + what) + '.png')); await ui.wait(3500); screen('dropped ' + what); await pic('dropped ' + what); await say();
  if (ui.win) execSync(`python -c "import ctypes,sys; ctypes.windll.user32.PostMessageW(int(sys.argv[1]),0x10,0,0)" ${w.split(' ')[0]}`); else execSync(`xdotool windowactivate ${w.split(' ')[0]} key alt+F4`); await ui.wait(1000);
}
/** Where a place of the page is on the screen. */
async function target([x, y]) { const l = g.desk('windows').split('\n').find((l) => (ui.win ? /\| Axial$/ : / Axial$/).test(l.trim())); const n = l.match(/-?\d+/g).map(Number); const [X, Y] = ui.win ? n.slice(2, 4) : l.match(/X=(-?\d+) Y=(-?\d+)/).slice(1).map(Number); const s = ui.win ? await p.run('devicePixelRatio') : 1; return [Math.round(X + x * s), Math.round(Y + y * s)]; }
export const place = target;
