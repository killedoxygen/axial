// Ends Axial the hard way at a chosen moment, opens it again and looks at what is left.
import { execSync, spawn } from 'node:child_process';
import { openSync, writeSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import * as ui from './ui.mjs';
import { queue } from './play.mjs';
const { win, wait } = ui;
export const APP = process.env.AXIAL_APP ?? (win ? process.env.LOCALAPPDATA + '\\Axial\\axial-desktop.exe' : homedir() + '/Downloads/Axial.AppImage');
export const list = () => (win ? execSync('tasklist').toString().split('\n').filter((l) => /axial|java/i.test(l)).map((l) => l.slice(0, 34).replace(/\s+/g, ' ')).join(', ') : execSync("ps -eo pid,comm | grep -iE 'axial-desktop|java' | tr '\\n' ',' || true").toString());
export function kill() {
  if (win) { try { execSync('taskkill /F /IM axial-desktop.exe', { stdio: 'pipe' }); } catch {} return; }
  for (const x of execSync("pgrep -f 'WebKitWebDriver|axial-desktop' || true").toString().trim().split('\n')) try { if (+x && +x !== process.pid) process.kill(+x, 'SIGKILL'); } catch {}
}
export async function open(settle = 5000) {
  if (win) { const out = openSync((process.env.RUNNER_TEMP ?? tmpdir()) + '\\axial.log', 'a'); writeSync(out, '=== opened\n'); spawn(APP, [], { detached: true, stdio: ['ignore', out, out], env: { ...process.env, GALLIUM_DRIVER: 'llvmpipe', RUST_LOG: process.env.RUST_LOG ?? 'info' } }).unref(); await wait(2500); }
  else await ui.start(APP, { RUST_LOG: process.env.RUST_LOG ?? 'info' });
  const p = await ui.connect(); await p.until(/\S/, 30000); await wait(settle); return p;
}
export const states = async (p) => (await p.api('instances')).instances.map((i) => `${i.name}=${i.launch_action.state_id}`).join(', ');
/** start(p) begins something; when(queue) says that the moment has come; `more` ms later Axial dies. */
export async function interrupt(p, name, start, when, more = 0, { limit = 240, after } = {}) {
  await start(p); let q, seen = false; const labels = [];
  for (const t0 = Date.now(); Date.now() - t0 < 90000; await wait(15)) { q = await p.api('install/queue'); const l = q.active?.progress?.label; if (l && l !== labels.at(-1)) labels.push(l); if (q.active) seen = true; if (when(q)) break; if (seen && !q.active && !q.items.length) { console.log(name, 'was over before the moment', labels); break; } }
  if (more) await wait(more); const at = await p.api('install/queue').then((q) => q.active?.progress?.label ?? 'nothing active', () => '?'); kill(); await wait(1500);
  p = await open(); const versions = await p.api('versions').then((v) => 'versions ok', (e) => e.message.slice(0, 90)); await p.pic(name + '-again');
  console.log(`== ${name}: died at "${at}" (${labels.join(' > ')}); after opening: ${versions}; ${await states(p).catch((e) => e.message.slice(0, 120))}`);
  const done = await queue(p, limit).then((q) => `queue empty after ${q.seconds} s ${JSON.stringify(q.failures ?? [])}`, async (e) => e.message + ' ' + JSON.stringify((await p.api('install/queue')).active?.progress)); await wait(2500);
  console.log('  ', done, '|', await states(p).catch((e) => e.message.slice(0, 120)), '|', (await p.text()).split('\n').slice(4, 14).join(' / ')); await p.pic(name + '-end'); if (after) await after(p); return p;
}
export const label = (re) => (q) => re.test(q.active?.progress?.label ?? '');
/** New instance through the window, without waiting for the installation. */
export const make = (name, loader, version) => async (p) => {
  await p.click('css:button[aria-label="New instance"]'); await wait(1200); await p.click('css:input[aria-label="New instance"], input[placeholder="New instance"]'); await p.type(name); await p.click(`css:[role=dialog] button[aria-label="${loader}"], button[aria-label="${loader}"]`); await wait(400);
  await p.click('css:input[aria-label="Minecraft version"]'); await p.type(version); await wait(1500); await p.key('Enter'); await wait(700); await p.click('css:[role=dialog] button.cp-btn--lg.cp-btn--primary, .cp-modal-overlay button.cp-btn--lg.cp-btn--primary');
};
