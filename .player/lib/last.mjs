// The last round before rc.8: closing at once, the automatic normal start, and what stands in the windows meanwhile.
import { execSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
import * as m from './keep.mjs';
import * as c from './close.mjs';
import * as r from './round.mjs';
const { win, wait } = ui, ORDER = join(homedir(), 'lab-crash.txt'), STARTS = join(homedir(), 'lab-starts.txt');
const read = (f) => { try { return readFileSync(f, 'utf8'); } catch { return ''; } };
const secs = (t) => ((Date.now() - t) / 1000).toFixed(1);
const short = (s) => s?.slice(0, 8) ?? '-';

/** Closes Axial with its button and tells how long it takes, whether it asks anything, and what goes on. */
export async function leave(how = 'button') {
  const was = c.pids(), games = m.games().map((j) => j.pid), t = Date.now(); await c.ways[how](); const clicked = Date.now(); let shots = 0, window, gone;
  while (Date.now() - clicked < 30000) {
    const w = c.windows(); if (!w.length && !window) window = secs(clicked); const left = c.pids().filter((x) => was.includes(x)); if (!left.length) { gone = secs(clicked); break; }
    if (Date.now() - clicked > [700, 3000, 9000][shots]) { c.shot(r.tag(`still open after the click`)); shots++; console.log(`   +${secs(clicked)} s: windows ${w.map((x) => x.title).join(' | ') || 'none'}; page: ${(await Promise.race([r.page(200), wait(1500).then(() => 'no answer')]))}`); } await wait(50);
  }
  await wait(1500); const now = m.games().map((j) => j.pid);
  console.log(`   closed with ${how}: window gone after ${window ?? 'NEVER'} s, Axial gone after ${gone ?? 'NEVER'} s; games before ${games.join(' ') || '-'}, after ${now.join(' ') || '-'}; left: ${c.left().join(', ') || 'nothing'}`); return !!gone;
}
/** Opens Axial again and says what it does by itself for so long: installations, sessions, games. */
export async function back(ms = 1500) { st.kill(); await wait(1500); const t = Date.now(); const p = r.use(await st.open(ms)); console.log(`   opened again, looked at after ${secs(t)} s`); return p; }
const queued = (q) => (q.active ? `${q.active.title} "${q.active.progress?.label}" ${Math.round(q.active.progress?.progress_pct ?? 0)}` : 'nothing active') + (q.items.length ? `; waiting ${q.items.map((x) => x.title).join(', ')}` : '') + (q.failures?.length ? `; FAILED ${q.failures.map((x) => x.failure_view_model?.summary ?? x.label).join(' | ')}` : '');
/** Follows the queue until it is empty, without touching anything. */
export async function goesOn(limit = 420, after = 15) {
  const t = Date.now(); let last = '', empty = 0, shots = 0, started = new Set(); while (Date.now() - t < limit * 1000) {
    const q = await r.p.api('install/queue').catch((e) => ({ items: [], error: e.message })), s = queued(q).replace(/ \d+/g, ''); for (const x of await m.sessions(r.p).catch(() => [])) started.add(short(x.session_id));
    if (s !== last) { console.log(`   +${secs(t)} s ${queued(q)}${q.error ? ' ' + q.error.slice(0, 80) : ''}`); last = s; if (shots++ < 2) await r.pic('goes on'); }
    if (q.active || q.items.length) empty = 0; else empty ||= Date.now(); if (empty && Date.now() - empty > after * 1000) break; await wait(300);
  }
  console.log(`   queue empty: ${empty ? secs(t) - after : 'NO'}; ${await st.states(r.p)}; sessions ${[...started].join(' ') || 'none'}; games ${m.games().length}`); await r.say(300); return [...started];
}
export const moment = async (re, limit = 120) => { const t = Date.now(); let l; while (Date.now() - t < limit * 1000) { const q = await r.p.api('install/queue'); l = q.active?.progress?.label ?? ''; if (re.test(l)) return l; await wait(20); } throw Error('the moment did not come; last: ' + l); };

/** What the lab's mod does in the next starts: "native", "throw", "exit", "halt" or "wait". */
export const order = (what, count = 1) => writeFileSync(ORDER, `${what} ${count}`);
export const calm = () => rmSync(ORDER, { force: true });
export const starts = (from = 0) => read(STARTS).split('\n').filter(Boolean).map((l) => l.split(' ')).filter((l) => +l[0] >= from).map(([at, pid, where, how, what]) => ({ at: +at, pid: +pid, where, how, what }));
const appLogs = () => [ui.appLog, join(process.env.RUNNER_TEMP ?? tmpdir(), 'axial.log'), c.log].map(read).join('\n').replace(/\x1b\[[0-9;]*m/g, '');
/** A new version of the crashing mod: Axial prepares the instance again, because its mods have changed. Ends when that is done. */
export async function fresh(name, version, loader = 'fabric', limit = 300) {
  calm(); const i = await g.find(r.p, name), t = Date.now(); m.helper(i, loader, version); await r.p.click('Instances').catch(() => {}); await wait(1200); await m.go(r.p, name); let quiet = Date.now(), seen = 0;
  while (Date.now() - t < limit * 1000) { const text = await r.p.run('document.body.innerText').catch(() => ''); const busy = /next start faster|Speeding up/i.test(text) || m.javas().length; seen = starts(t).filter((s) => s.where === 'rehearsal').length; if (busy) quiet = Date.now(); if (Date.now() - quiet > (seen ? 9000 : 45000)) break; await wait(700); }
  console.log(`   lab mod ${version}: rehearsals ${seen}, quiet after ${secs(t)} s`); return i;
}
/** Follows a start as the player sees it, until its title, or until nothing happens any more. */
export async function trace(i, { from = Date.now(), limit = 200, onStart, quietFor = 12 } = {}) {
  let last = '', shots = 0, idle = 0, title = null, count = 0; const seen = new Set();
  while (Date.now() - from < limit * 1000) {
    const all = (await m.sessions(r.p).catch(() => [])).filter((s) => s.instance_id === i.id), s = all.at(-1); const button = await r.p.run(`[...document.querySelectorAll('.cp-view button')].filter(e=>e.offsetWidth).slice(0,2).map(e=>e.innerText.trim().replace(/\\s+/g,' ')).join(' | ')+' :: '+[...document.querySelectorAll('.cp-toast,[role=status],[role=alert]')].map(e=>e.innerText.trim().replace(/\\s+/g,' ')).filter(Boolean).slice(0,3).join(' || ')`).catch((e) => e.message.slice(0, 80));
    const line = `sessions ${all.length}; ${short(s?.session_id)} ${s?.phase} "${s?.view_model?.label ?? ''}" pid ${s?.pid ?? '-'} exit ${s?.exit_code ?? '-'} ${s?.outcome ? s.outcome.reason : ''}; ${button}`; if (line.replace(/\d+:\d\d|\d+ ?s\b|\d+%/g, '') !== last) { console.log(`   +${secs(from)} s ${line.slice(0, 420)}`); last = line.replace(/\d+:\d\d|\d+ ?s\b|\d+%/g, ''); if (shots++ < 9) await r.pic(`start ${short(s?.session_id)} ${s?.phase}`); }
    for (const x of starts(from)) if (x.where === 'game' && !seen.has(x.pid)) { seen.add(x.pid); count++; console.log(`   +${((x.at - from) / 1000).toFixed(1)} s START ${count}: pid ${x.pid}, ${x.how}, ${x.what}`); await onStart?.(count, x); }
    if (/Sound engine started|OpenAL initialized|Error starting SoundSystem/i.test(g.text(i)) && fromLog(i) >= from && m.games().length) { title = secs(from); break; }
    const live = s && !s.view_model?.terminal; if (live || m.games().length) idle = 0; else idle ||= Date.now(); if (idle && Date.now() - idle > quietFor * 1000) break; await wait(200);
  }
  await wait(3000); r.screen('screen after the start'); await r.pic('page after the start'); await r.say(500); const list = starts(from).filter((x) => x.where === 'game');
  console.log(`   => ${list.length} start(s): ${list.map((x) => `${x.how} ${x.what}`).join(', ')}; title ${title ? 'after ' + title + ' s' : 'never'}; games now ${m.games().length}`); return { starts: list, title };
}
const fromLog = (i) => { try { return statSync(join(g.folder(i), 'logs/latest.log')).mtimeMs; } catch { return 0; } };
/** How Axial itself says that it started the last games. */
export const runtimes = (n = 3) => (appLogs().match(/Selected launch runtime.*$/gm) ?? []).slice(n ? -n : Infinity).map((l) => l.replace('Selected launch runtime', '').trim());
/** Ends a game from outside: Task Manager's way on Windows, a signal on Linux. */
export const outside = (pid, how) => { if (win) execSync(`taskkill /F /PID ${pid}`, { stdio: 'pipe' }); else process.kill(pid, how); console.log(`   ended from outside with ${win ? 'the call of the Task Manager' : how}`); };
/** One case of the automatic start. */
export async function attempt(name, version, what, count, { loader, ...options } = {}) {
  const i = await fresh(name, version, loader); if (what) order(what, count); const from = Date.now(); await r.p.click('Launch', { limit: 15000 }); const out = await trace(i, { from, ...options }); out.runtimes = runtimes(out.starts.length); console.log('   Axial says', out.runtimes.join(' ; ') || 'nothing'); calm();
  if (m.games().length) { await r.p.click('Stop', { limit: 4000 }).catch((e) => console.log('   no Stop:', e.message.slice(0, 100))); console.log('   stopped after', await g.quit(r.p, i, 60), 's'); } return out;
}
/** The names above the list of instances, and whether every cell begins under its name. */
export async function columns() {
  await r.p.click('Instances'); await wait(1500); await r.p.click('List'); await wait(1200); await r.pic('instances');
  const at = await r.p.run(`[...document.querySelectorAll('.cp-library-table > .cp-tr')].map(row=>[...row.children].map(e=>{const b=e.getBoundingClientRect();return (e.innerText.trim().replace(/\\s+/g,' ').slice(0,28)||'-')+' @'+Math.round(b.left)+'+'+Math.round(b.width)}))`);
  for (const row of at) console.log('  ', row.join(' | ')); const left = (row) => row.map((c) => c.match(/@(-?\d+)/)[1]).join(); console.log('   column Mods:', at[0]?.some((c) => /^mods /i.test(c)) ? 'STILL THERE' : 'gone', '; lined up:', at.length > 1 && at.every((row) => left(row) === left(at[0])));
}
/** Presses Quit Game on the title screen. With and without a Mods button; on Linux both can lie 20 higher. */
export async function quitTitle() { for (const y of [307, 284, ...(win ? [] : [264])]) { if (!m.games().length) break; await m.inGame((w, h) => [w / 2 + 100, h / 4 + y]); const e = await m.gone(12); console.log(`   Quit Game (${y}): ${e}`); } return !m.games().length; }
/** Leaves the world through the pause menu, if one is open, and quits the game with its own button. */
export async function quitGame(i, world) {
  await r.front(); if (world) { g.desk('key', 'Escape'); await wait(1500); r.screen('pause menu'); const t = Date.now(); let saved = null; for (const y of win ? [267, 229] : [267, 247, 229, 209]) { await m.inGame((w, h) => [w / 2, h / 4 + y]); saved = await g.said(i, /Stopping server|Saving worlds/, t - 60000, 5); if (saved !== null) break; } console.log('   the world is', saved === null ? 'NOT saved' : 'saved'); await wait(5000); r.screen('title again'); }
  const t = Date.now(); await quitTitle(); console.log('   ready again after', await g.quit(r.p, i, 60), 's;', secs(t), 's in all'); await r.pic('after Quit Game'); await r.say(300);
}
/** Many small files, so that a copy takes a while. */
export function pad(dir, count = 20000, size = 80000) { const t = Date.now(), b = randomBytes(size + 4096); for (let n = 0; n < count; n++) { const d = join(dir, String(n % 40)); if (n < 40) mkdirSync(d, { recursive: true }); writeFileSync(join(d, n + '.bin'), b.subarray(n % 4096, (n % 4096) + size)); } console.log(`   ${count} files written in ${secs(t)} s`); }
/** What lies in a folder: every entry with the number of files in it. */
export const holds = (dir) => { try { return readdirSync(dir).map((n) => { try { return `${n} (${readdirSync(join(dir, n), { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).length} files)`; } catch { return n; } }); } catch { return []; } };
export const until = async (what, limit = 60, every = 100) => { const t = Date.now(); while (Date.now() - t < limit * 1000) { const v = await what(); if (v) return v; await wait(every); } return null; };
