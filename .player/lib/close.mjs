// Closing Axial the way a player does it: with the mouse, the keys and the system, and opening it again at once.
import { execFileSync, execSync, spawn } from 'node:child_process';
import { openSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
const { win, wait } = ui; const quiet = { stdio: ['ignore', 'pipe', 'ignore'] };
export const log = join(tmpdir(), 'axial-plain.log');
/** Axial's own processes, not its helpers. */
export const pids = () => { const out = win ? execSync('tasklist /FI "IMAGENAME eq axial-desktop.exe" /FO CSV /NH', quiet).toString().match(/axial-desktop\.exe","(\d+)/g)?.map((x) => +x.match(/(\d+)$/)[1]) ?? [] : execSync("ps -eo pid=,comm=,stat= | awk '$2 ~ /^axial-desktop/ && $3 !~ /Z/ {print $1}'", quiet).toString().split('\n').filter(Boolean).map(Number); return out; };
/** Everything that belongs to Axial: itself, its window's processes, the package, Java. */
export const left = () => (win
  ? execFileSync('powershell', ['-NoProfile', '-Command', "Get-CimInstance Win32_Process | ? { $_.Name -match '^(axial|java)' -or ($_.Name -match 'msedgewebview2' -and $_.CommandLine -match 'killedoxygen') } | % { \"$($_.Name) $($_.ProcessId)\" }"], quiet).toString().trim().split(/\r?\n/).filter(Boolean)
  : execSync("ps -eo pid=,comm=,stat= | awk '($2 ~ /^axial-desktop|^java|WebKit(Web|Net|GPU)|^Axial|AppIm|bwrap|xdg-dbus-proxy/) && $3 !~ /Z/ {print $2, $1}'", quiet).toString().split('\n').filter(Boolean));
export function windows() { return g.desk('windows').split('\n').map((l) => l.trim()).filter((l) => (win ? /\| Axial/ : / Axial( |$)/).test(l)).map((l) => { const title = win ? l.split('| ')[1] : l.replace(/^.*SCREEN=\d+ +/, ''); const n = win ? l.match(/-?\d+/g).slice(2, 6).map(Number) : l.match(/=(-?\d+)/g).slice(1).map((x) => +x.slice(1)); return { id: l.split(' ')[0], title, box: win ? n : [n[0], n[1], n[0] + n[2], n[1] + n[3]] }; }); }
export const main = () => windows().find((x) => x.title === 'Axial');
/** A double click on the icon, nothing more: no debugging port, no driver. */
export function open(app = st.APP, env = {}) { const out = openSync(log, 'a'); const c = spawn(app, [], { detached: true, stdio: ['ignore', out, out], env: { ...process.env, RUST_LOG: 'info', NO_COLOR: '1', ...(win ? { GALLIUM_DRIVER: 'llvmpipe' } : {}), ...env } }); c.unref(); return c.pid; }
export const until = async (what, limit, every = 60) => { const t = Date.now(); while (Date.now() - t < limit) { const v = await what(); if (v) return { v, ms: Date.now() - t }; await wait(every); } return null; };
export async function shown(limit = 25000) { return until(() => { const w = windows(); return w.some((x) => /could not/i.test(x.title)) ? 'could not start' : w.find((x) => x.title === 'Axial') ? 'open' : null; }, limit, 200); }
const front = (w) => g.desk('front', w.id);
/** The close button: 23 from the right and the top of what the window shows. */
const corner = (w) => { if (!win) return [w.box[2] - 23, w.box[1] + 23]; const [r, t] = execFileSync('python', ['-c', 'import ctypes,sys\nfrom ctypes import wintypes as w\nu=ctypes.windll.user32; u.SetProcessDPIAware(); h=w.HWND(int(sys.argv[1])); r=w.RECT(); u.GetClientRect(h,ctypes.byref(r)); p=w.POINT(r.right,0); u.ClientToScreen(h,ctypes.byref(p)); print(p.x,p.y)', w.id]).toString().trim().split(' ').map(Number); return [r - 23, t + 23]; };
export const ways = {
  async button() { const w = main(); front(w); await wait(250); const [x, y] = corner(w); g.desk('click', x, y); },
  async keys() { const w = main(); front(w); await wait(250); if (win) execFileSync('python', ['-c', 'import ctypes,time\nu=ctypes.windll.user32\nfor k,f in ((0x12,0),(0x73,0),(0x73,2),(0x12,2)): u.keybd_event(k,0,f,0); time.sleep(.05)']); else execSync('xdotool key alt+F4'); },
  /** What Windows does at logout and shutdown; on Linux the end of the session. */
  async session() { if (win) console.log('   ', execFileSync('python', ['-X', 'utf8', join(process.env.PLAYER, 'lib/session_end.py'), ...pids().map(String)]).toString().trim()); else for (const p of pids()) process.kill(p, 'SIGTERM'); },
  /** Linux: the screen goes away. */
  async screen() { const w = main(); execSync(`xdotool windowkill ${w.id}`, quiet); },
};
export const shot = (name) => { try { g.desk('shot', join(ui.OUT, name + '.png')); } catch {} };
/** Closes and opens again `gap` ms after the click. Says what the player sees. */
export async function again(n, how, gap, count) {
  const before = pids(); const t = Date.now(); await ways[how](); const clicked = Date.now(); await wait(gap); open(); const opened = Date.now();
  const gone = await until(() => !pids().some((p) => before.includes(p)), 20000); await wait(1200); const s = await shown(); await wait(2500); const now = pids(), w = windows(); shot(`${String(n).padStart(2, '0')}-${how}-${gap}`);
  const good = s?.v === 'open' && now.length === 1 && gone && w.length === 1; count[good ? 'good' : 'bad'] = (count[good ? 'good' : 'bad'] ?? 0) + 1;
  console.log(`${good ? 'ok ' : 'BAD'} ${n} ${how}, opened ${opened - clicked} ms after: the old one gone ${gone ? ((opened + gone.ms - clicked) / 1000).toFixed(1) + ' s after' : 'NEVER'}; window ${s?.v ?? 'none'}; processes ${now.length}; windows ${w.map((x) => x.title).join(' | ')}`); return good;
}
