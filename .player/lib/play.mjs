// Presses Play in the window and follows the game. play(p, name, {...}) keeps what a player sees and how long it took.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { win, wait, OUT, profile } from './ui.mjs';
const py = win ? 'python' : 'python3', D = join(import.meta.dirname, 'desk.py');
export const desk = (...a) => execFileSync(py, ['-X', 'utf8', D, ...a.map(String)], { encoding: 'utf8', timeout: 60000 });
export const find = async (p, name) => (await p.api('instances')).instances.find((i) => i.name === name);
export const queue = async (p, limit = 600) => { for (let i = 0; i < limit; i += 2) { const q = await p.api('install/queue'); if (!q.active && !q.items.length) return { seconds: i, failures: q.failures?.map((f) => f.failure_view_model ?? f) }; await wait(2000); } throw Error('still installing'); };
export const ready = async (p, name, limit = 60) => { let i; for (let n = 0; n < limit; n++) { i = await find(p, name); if (i.launch_action.launchable || i.launch_action.state_id === 'ready') return i; await wait(1000); } throw Error(`${name} cannot start: ${i.launch_action.state_id} ${i.status_detail}`); };
export const folder = (i) => join(profile, 'instances', i.id);
const log = (i) => join(folder(i), 'logs/latest.log');
export const text = (i) => { try { return readFileSync(log(i), 'utf8'); } catch { return ''; } };
/** Waits for a line in the game's own log, written since `from`. */
export async function said(i, re, from, limit = 180) { for (const t0 = Date.now(); Date.now() - t0 < limit * 1000; await wait(100)) { try { if (statSync(log(i)).mtimeMs >= from && re.test(text(i))) return (Date.now() - from) / 1000; } catch {} } return null; }
export async function session(p, i) { const s = await p.api('launch/sessions').catch(() => null); const all = s?.sessions ?? s ?? []; return Array.isArray(all) ? all.find((x) => x.instance_id === i.id && !x.view_model?.terminal) : null; }
/** From the click on Play until the last texture is loaded, then a picture of the screen. */
export async function press(p, i, label, { click = 'Play', after = 6, limit = 180 } = {}) {
  const from = Date.now(); if (click) await p.click(click);
  const seen = await said(i, /Sound engine started|OpenAL initialized|Error starting SoundSystem/i, from, limit); await wait(after * 1000);
  const t = text(i), atlas = (t.match(/Created: .*atlas/g) ?? []).length;
  desk('shot', join(OUT, label + '.png'));
  console.log(label, 'sound after', seen, 's; atlases', atlas, '; mods', t.match(/[Ll]oading (\d+) mods/)?.[1] ?? '-', '; errors', (t.match(/^.*\/(ERROR|FATAL)\].*$/gm) ?? []).slice(0, 4).map((l) => l.slice(0, 160)));
  return seen;
}
export async function quit(p, i, limit = 60) { for (let n = 0; n < limit; n++) { const now = await p.api('instances/' + i.id); if (now.launch_action.state_id === 'ready' || now.launch_action.launchable) return n; await wait(1000); } return null; }
export const launches = () => existsSync(join(profile, 'instances'));
/** Searches for something in Discover and presses its Add button. */
export async function add(p, name) {
  await p.click('css:.cp-view input[type=search], .cp-view input'); await p.run(`(()=>{const i=[...document.querySelectorAll('.cp-view input')].find(e=>e.offsetWidth);i.select();return 1})()`);
  await p.key('Backspace'); await p.type(name); await wait(2500);
  const ok = await p.run(`(()=>{document.querySelectorAll('[data-lab]').forEach(e=>e.removeAttribute('data-lab'));const all=[...document.querySelectorAll('button')].filter(e=>e.offsetWidth);const at=all.findIndex(b=>(b.getAttribute('aria-label')||b.innerText).trim()===${JSON.stringify(name)});const b=all.slice(at+1).find(b=>/^Add/.test(b.innerText.trim()));if(at<0||!b)return false;b.setAttribute('data-lab','add');return true})()`);
  if (!ok) throw Error('not found in Discover: ' + name);
  await p.click('css:[data-lab=add]');
}
/** The New instance window, as a player fills it in. */
export async function create(p, name, loader, version, shot) {
  await p.click('css:button[aria-label="New instance"]'); await wait(1500);
  await p.click('css:input[aria-label="New instance"], input[placeholder="New instance"]'); await p.type(name); await wait(300);
  await p.click(`css:[role=dialog] button[aria-label="${loader}"], button[aria-label="${loader}"]`); await wait(500);
  await p.click('css:input[aria-label="Minecraft version"]'); await p.type(version); await wait(1500); if (shot) await p.pic(shot + '-version'); await p.key('Enter'); await wait(800);
  if (shot) await p.pic(shot + '-filled'); await p.click('css:[role=dialog] button.cp-btn--lg.cp-btn--primary, .cp-modal-overlay button.cp-btn--lg.cp-btn--primary'); await wait(2500); if (shot) await p.pic(shot + '-made');
  const q = await queue(p); console.log(name, 'installed after', q.seconds, 's', JSON.stringify(q.failures)); return ready(p, name, 90);
}
