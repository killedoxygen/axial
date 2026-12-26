// Games that outlive Axial: what the reopened Axial shows about them, and what Axial costs while a game runs.
import { execSync } from 'node:child_process';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
const { win, wait } = ui;
const ps = (c) => execSync(`powershell -NoProfile -Command "${c}; exit 0"`).toString().trim();
/** The games as the system sees them: process, when it started, the folder it belongs to. Command lines are not shown. */
export function javas() {
  if (win) return ps(`Get-CimInstance Win32_Process -Filter \\"Name like 'java%'\\" | ForEach-Object { $_.ProcessId.ToString() + ' ' + ([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds() + ' ' + $_.ParentProcessId + ' ' + ($_.CommandLine -match '--gameDir') }`).split('\n').filter(Boolean).map((l) => l.trim().split(' ')).map(([pid, at, parent, game]) => ({ pid: +pid, at: +at, parent: +parent, game: game === 'True' }));
  return execSync("ps -C java -o pid=,ppid=,etimes= || true").toString().split('\n').filter((l) => l.trim()).map((l) => l.trim().split(/\s+/).map(Number)).map(([pid, parent, age]) => { let game = false, at = Date.now() - age * 1000; try { game = readFileSync(`/proc/${pid}/cmdline`, 'utf8').includes('--gameDir'); } catch {} return { pid, at, parent, game }; });
}
export const games = () => javas().filter((j) => j.game);
export const sessions = async (p) => (await p.api('launch/sessions')).sessions;
/** The page of an instance; its button in the sidebar carries the state behind the name. */
export async function go(p, name) { await p.click(`css:button[aria-label="${name}"], button[aria-label^="${name}: "]`); await wait(1500); }
/** What the game has printed into its two files, in lines. */
const rawLines = (id) => { try { const dir = execSync(win ? `dir /s /b "${ui.profile}\\*${id}.out"` : `find '${ui.profile}' -name '*${id}.out'`, { stdio: ['ignore', 'pipe', 'ignore'] }).toString().trim().split(/\r?\n/)[0]; return [dir, dir.replace(/out$/, 'err')].map((f) => readFileSync(f, 'utf8').split('\n').length - 1).join(' + '); } catch { return 'no'; } };
/** Everything a player sees about one instance, next to what the system says. */
export async function look(p, name, shot, { tab } = {}) {
  await go(p, name); const i = await g.find(p, name), all = (await sessions(p)).filter((s) => s.instance_id === i.id), s = all.at(-1);
  const page = await p.run(`(()=>({head:(document.querySelector('.cp-view')?.innerText??'').split('\\n').filter(Boolean).slice(0,7).join(' / '),buttons:[...document.querySelectorAll('.cp-view button')].filter(e=>e.offsetWidth).slice(0,3).map(e=>(e.innerText.trim()||e.getAttribute('aria-label')||'?')+(e.disabled?' (off)':'')).join(' | '),notices:[...document.querySelectorAll('.cp-toast,[role=status],[role=alert]')].map(e=>e.innerText.trim().replace(/\\s+/g,' ')).filter(Boolean).slice(0,3)}))()`);
  console.log(`[${name}] ${i.launch_action.state_id} | ${page.head} | ${page.buttons} | ${JSON.stringify(page.notices)}`);
  if (s) {
    const real = games().find((j) => j.pid === s.pid); const e = (await p.api(`launch/${s.session_id}/logs`).catch((x) => ({ entries: [{ text: x.message }] }))).entries, texts = e.map((x) => x.text ?? x.line ?? JSON.stringify(x));
    const raw = rawLines(s.session_id), last = e.at(-1)?.sequence;
    console.log(`   session ${s.phase} pid ${s.pid}${real ? ` (runs, started ${((s.started_at_ms - real.at) / 1000).toFixed(1)} s off the system's time)` : ' (no such game)'}; stop ${s.stop_allowed}; outcome ${s.outcome ? s.outcome.reason + ': ' + s.outcome.summary : '-'}; log ${e.length} entries, first "${(texts[0] ?? '').slice(0, 70)}", last "${(texts.at(-1) ?? '').slice(0, 70)}"; numbered ${e[0]?.sequence} to ${last}, the files hold ${raw} lines${e.some((x) => x.truncated) ? '; some lines are cut' : ''}`);
  }
  if (tab) { await p.click(tab); await wait(1500); }
  if (shot) await p.pic(shot); return { i, s, page };
}
/** Processor seconds of Axial, of its window and of the game, and how much they used in between. */
function used() {
  const out = { Axial: 0, window: 0, game: 0 };
  if (win) { for (const l of ps(`Get-Process axial-desktop,msedgewebview2,java,javaw -ErrorAction SilentlyContinue | ForEach-Object { $_.ProcessName + ' ' + $_.CPU.ToString([Globalization.CultureInfo]::InvariantCulture) }`).split('\n')) { const [n, c] = l.trim().split(' '); out[/axial/.test(n) ? 'Axial' : /edge/.test(n) ? 'window' : 'game'] += +c || 0; } return out; }
  for (const l of execSync('ps -eo pid=,comm=').toString().split('\n')) { const [pid, comm] = l.trim().split(/\s+/); let exe = ''; const k = comm === 'java' ? 'game' : /WebKit(Web|Net|GPU)/.test(comm) ? 'window' : /axial-desktop/.test(comm) ? 'Axial' : ''; if (!k) continue; try { const f = readFileSync(`/proc/${pid}/stat`, 'utf8').split(') ')[1].split(' '); out[k] += (+f[11] + +f[12]) / 100; } catch {} }
  return out;
}
export async function cost(label, seconds = 30) { const a = used(), t = Date.now(); await wait(seconds * 1000); const b = used(), s = (Date.now() - t) / 1000; console.log(`${label}: over ${s.toFixed(0)} s, in % of one core: ${Object.keys(a).map((k) => `${k} ${((100 * (b[k] - a[k])) / s).toFixed(1)}`).join(', ')}`); }
/** Clicks inside the game's own window, at a place counted from its upper left corner. */
export async function inGame(x, y, title = 'Minecraft') {
  for (const l of g.desk('windows').split('\n')) {
    let at; if (win) { const m = /^\d+ \d+ \((-?\d+), (-?\d+), (-?\d+), (-?\d+)\) (?:GLFW\S*|SDL_app|LWJGL) \| (.*)$/.exec(l.trim()); if (!m || (title !== 'Minecraft' && !m[5].startsWith(title))) continue; at = [+m[1] + 8, +m[2] + 31, m[3] - m[1] - 16, m[4] - m[2] - 39]; g.desk('focus', m[5]); }
    else { const m = /X=(-?\d+) Y=(-?\d+) WIDTH=(\d+) HEIGHT=(\d+).*? (Minecraft.*)$/.exec(l); if (!m || !m[5].startsWith(title)) continue; at = [+m[1], +m[2], +m[3], +m[4]]; g.desk('focus', 'Minecraft'); }
    await wait(1200); g.desk('click', at[0] + 6, at[1] + 6); await wait(700); const [tx, ty] = typeof x === 'function' ? x(at[2], at[3]) : [x, y]; g.desk('click', at[0] + Math.round(tx), at[1] + Math.round(ty)); return at;
  }
  console.log('no game window', g.desk('windows')); return null;
}
/** Where Quit Game is on the title screen, for a window of this size with the usual size of buttons. */
export const QUIT = { mods: [(w, h) => [w / 2 + 100, h / 4 + 307]], plain: [(w, h) => [w / 2 + 100, h / 4 + 284]] };
/** A game that has been started before does not show its welcome page. */
export const known = (i) => { const f = join(g.folder(i), 'options.txt'); let t = ''; try { t = readFileSync(f, 'utf8'); } catch {} writeFileSync(f, t.replace(/^onboardAccessibility:.*\r?\n/m, '') + 'onboardAccessibility:false\n'); };
/** Ends Axial the hard way and shows that the game goes on. */
export async function end(st, label) { const before = games().map((j) => j.pid); st.kill(); await wait(4000); const now = games().map((j) => j.pid); console.log(`-- ${label}: Axial ended; games before ${before} after ${now}; left: ${st.list()}`); return before.length === now.length; }
export const gone = async (limit = 60) => { const t = Date.now(); while (games().length && Date.now() - t < limit * 1000) await wait(250); return games().length ? 'still runs' : ((Date.now() - t) / 1000).toFixed(1) + ' s'; };
/** A second Play, asked for the way the window asks. */
export const again = (p, i) => p.api('launch', 'POST', { instance_id: i.id }).then((s) => 'STARTED ' + s.session_id.slice(0, 8), (e) => 'refused: ' + e.message.slice(0, 160));
/** Builds the lab's helper (or, with a loader, its crashing mod) on this machine and puts it into the mods folder of an instance. */
export function helper(i, loader, version = '1.0') {
  const src = join(process.env.PLAYER, loader ? 'crash' : 'helper'), out = join(process.env.RUNNER_TEMP, `lab-${loader ?? 'helper'}-${version}`), stubs = out + '-stubs', home = process.env.JAVA_HOME_21_X64 ?? process.env.JAVA_HOME_17_X64 ?? process.env.JAVA_HOME, bin = (n) => `"${join(home, 'bin', n)}"`;
  const own = loader ?? 'fabric', all = (d) => readdirSync(d, { recursive: true }).filter((f) => /\.java$/.test(f)).map((f) => `"${join(d, f)}"`).join(' ');
  execSync(`${bin('javac')} --release 17 -d "${stubs}" ${all(join(process.env.PLAYER, 'crash', own, 'stub'))}`); execSync(`${bin('javac')} --release 17 -cp "${stubs}" -d "${out}" ${all(join(src, 'lab'))} ${loader ? `"${join(src, loader, 'Start.java')}"` : ''}`);
  const data = loader ? join(src, loader, 'mod') : src; for (const f of readdirSync(data, { recursive: true }).filter((f) => /\.(json|toml|mcmeta)$/.test(f))) { mkdirSync(join(out, f, '..'), { recursive: true }); writeFileSync(join(out, f), readFileSync(join(data, f), 'utf8').replace('"1.0"', `"${version}"`)); }
  mkdirSync(join(g.folder(i), 'mods'), { recursive: true }); execSync(`${bin('jar')} --create --file "${join(g.folder(i), 'mods', loader ? 'labcrash-1.0.jar' : 'labhelper-1.0.jar')}" -C "${out}" .`);
}
/** The harmless programs that the lab's mod started. */
export const children = () => (win ? execSync('tasklist /FI "IMAGENAME eq ping.exe" /NH').toString().split('\n').filter((l) => /^ping/i.test(l)).map((l) => +l.trim().split(/\s+/)[1]) : execSync("ps -C sleep -o pid=,args= || true").toString().split('\n').filter((l) => /sleep 1500/.test(l)).map((l) => +l.trim().split(' ')[0]));
