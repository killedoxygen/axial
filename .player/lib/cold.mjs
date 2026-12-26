// The first start of the day: opens Axial with an empty file cache, presses Launch as soon as it can be pressed, and says
// who read how much from the disk until the title screen. Linux only; the limits come from the control group "slow".
import fs from 'node:fs';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
import { sh } from './watch.mjs';
const G = '/sys/fs/cgroup/slow';
export const LIMITS = { hdd: 'rbps=60000000 wbps=60000000 riops=120 wiops=120', old: 'rbps=30000000 wbps=30000000 riops=60 wiops=60', laptop: 'rbps=150000000 wbps=100000000 riops=3000 wiops=1500', free: 'rbps=max wbps=max riops=max wiops=max' };
export function limit(name) {
  // The disk that carries /: the parent of its partition, or a mapped device itself.
  const disk = sh('s=$(findmnt -no SOURCE /); p=$(lsblk -ndo PKNAME $s | head -1); echo ${p:-$(basename $(readlink -f $s))}'), dev = sh(`lsblk -ndo MAJ:MIN /dev/${disk}`);
  // The hosted machine reads 64 MB ahead; an ordinary Linux reads 128 KB ahead.
  sh(`echo 128 | sudo tee /sys/block/${disk}/queue/read_ahead_kb`);
  sh(`sudo mkdir -p ${G}; echo +io | sudo tee /sys/fs/cgroup/cgroup.subtree_control; echo "${dev} ${LIMITS[name]}" | sudo tee ${G}/io.max; echo ${process.pid} | sudo tee ${G}/cgroup.procs`);
}
const kinds = {}, reads = {}, open = {}, helpers = {};
function kind(pid) {
  const known = kinds[pid]; if (/^(Axial|game)$/.test(known)) return known;
  let comm, args = ''; try { comm = fs.readFileSync(`/proc/${pid}/comm`, 'utf8').trim(); if (/java/.test(comm)) args = fs.readFileSync(`/proc/${pid}/cmdline`, 'utf8'); } catch { return known; }
  let exe = ''; try { exe = fs.readlinkSync(`/proc/${pid}/exe`); } catch {}
  if (/axial-desktop/.test(exe)) return (kinds[pid] = 'Axial');
  const game = /java/.test(comm) && args.includes('--gameDir'); if (/java/.test(comm) && !game && args) helpers[pid] = args.split('\0').slice(1).map((a) => a.replace(/=.*|\/.*/, '…').slice(0, 40)).slice(0, 14).join(' ');
  return (kinds[pid] = game ? 'game' : /java/.test(comm) ? 'helper java' : /^axial-desk/.test(comm) ? 'Axial' : /WebKit|bwrap/i.test(comm) ? 'window' : /AppIm|Axial/i.test(comm) ? 'package' : 'other');
}
function sample() {
  let game = false;
  for (const pid of fs.readFileSync(G + '/cgroup.procs', 'utf8').split('\n').filter(Boolean)) {
    if (+pid === process.pid) continue; const k = kind(pid); if (!k) continue;
    try { reads[pid] = +/^read_bytes: (\d+)/m.exec(fs.readFileSync(`/proc/${pid}/io`, 'utf8'))[1]; } catch {} if (k === 'game') game = true;
    if (k === 'Axial') try { for (const fd of fs.readdirSync(`/proc/${pid}/fd`)) { let f; try { f = fs.readlinkSync(`/proc/${pid}/fd/${fd}`); } catch { continue; } if (!f.startsWith(ui.profile) || /\.(db|sqlite3?)(-\w+)?$/.test(f)) continue; const part = f.slice(ui.profile.length + 1).split('/').slice(0, 3).map((x) => (/[0-9a-f]{8}/.test(x) ? '*' : x)).join('/'); try { if (!fs.statSync(f).isFile()) continue; } catch { continue; } open[part] = (open[part] ?? 0) + 1; } } catch {}
  }
  return game;
}
const total = () => { const t = {}; for (const pid in reads) t[kinds[pid]] = (t[kinds[pid]] ?? 0) + reads[pid] / 1e6; return t; };
/** What has been read since the cache was emptied, by file: the parts of each file that are in memory. */
const cached = (label) => { const t = Date.now(), out = sh(`find '${ui.profile}' ~/Downloads -type f -size +0 -print0 | xargs -0 fincore --bytes --noheadings --raw --output RES,SIZE,FILE | awk '$1>0'`), by = {}, all = out.split('\n').filter(Boolean).map((l) => { const [r, z, ...f] = l.split(' '); return [+r / 1e6, +z / 1e6, f.join(' ').replace(ui.profile + '/', '').replace(/[0-9a-f]{8}-[0-9a-f-]{27}/g, '<id>')]; });
  for (const [r, , f] of all) { const k = f.split('/').slice(0, 3).join('/'); by[k] = [(by[k]?.[0] ?? 0) + r, (by[k]?.[1] ?? 0) + 1]; }
  console.log(`   in memory ${label} (${((Date.now() - t) / 1000).toFixed(1)} s to ask), MB and files:`, Object.entries(by).sort((a, b) => b[1][0] - a[1][0]).slice(0, 14).map(([k, [r, n]]) => `${k} ${r.toFixed(1)} (${n})`).join('; '));
  console.log('   largest:', all.sort((a, b) => b[0] - a[0]).slice(0, 14).map(([r, z, f]) => `${f} ${r.toFixed(1)} of ${z.toFixed(1)}`).join('; ')); };
export async function cold(label, name, end = 420, again = false, files = false, killed = false) {
  st.kill(); sh("kill $(pgrep -x java) 2>/dev/null || true"); await ui.wait(2500); for (const o of [kinds, reads, open, helpers]) for (const k in o) delete o[k];
  sh('sync; echo 3 | sudo tee /proc/sys/vm/drop_caches'); const marks = []; let before = {};
  const mark = (what) => { sample(); const now = total(), part = Object.entries(now).map(([k, v]) => [k, v - (before[k] ?? 0)]).filter(([, v]) => v >= 0.5).map(([k, v]) => `${k} ${v.toFixed(0)}`).join(', '); before = now; marks.push([what, Date.now()]); console.log(`${label} ${((Date.now() - globalThis.openedAt) / 1000).toFixed(1)} s  ${what}  | MB read since the last line: ${part || '-'}`); };
  let begun = false, clicked = 0; const opening = ui.start(st.APP, { RUST_LOG: 'info' }).then(() => { begun = true; }); while (!begun) { try { sample(); } catch {} await Promise.race([opening, ui.wait(200)]); }
  const p = await ui.connect(); mark('window reachable');
  const i = await (async () => { for (;;) { const s = await p.run(`(()=>{const b=[...document.querySelectorAll('.cp-view button')].find(b=>/^(Launch|Play)$/.test(b.innerText.trim())&&!b.disabled&&b.offsetWidth);return b?b.innerText.trim():(document.querySelector('.cp-boot')?.innerText??document.querySelector('.cp-view')?.innerText??'').replace(/\\s+/g,' ').slice(0,80)})()`).catch(() => ''); if (/^(Launch|Play)$/.test(s)) { mark(`"${s}" can be pressed`); if (files) { cached('when the button can be pressed'); mark('asked'); } clicked = Date.now(); await p.click(s); mark('pressed'); return st; } sample(); await ui.wait(150); if (Date.now() - globalThis.openedAt > end * 1000) throw Error('never ready: ' + s); } })();
  let java = 0, line = 0, title = 0, at = 0, n = 0; const dir = fs.readdirSync(join(ui.profile, 'instances')).map((d) => join(ui.profile, 'instances', d, 'logs/latest.log')), fresh = () => dir.find((f) => { try { return fs.statSync(f).mtimeMs > clicked; } catch { return false; } });
  while (Date.now() - clicked < end * 1000) {
    const game = sample(); if (game && !java) { java = Date.now(); mark('Java runs'); if (files) { cached('when Java starts'); mark('asked'); } if (again) { sh('echo 3 | sudo tee /proc/sys/vm/drop_caches'); mark('file cache emptied again'); } }
    const f = fresh(); if (f) { if (!line) { line = Date.now(); mark('first line of the game log'); } if (!title && /Sound engine started|OpenAL initialized|Created: .*atlas.*gui/i.test(fs.readFileSync(f, 'utf8'))) { title = Date.now(); mark('resources loaded'); await ui.wait(2500); g.desk('shot', `${process.env.OUT}/${label}-title.png`); break; } }
    if (Date.now() - at > 15000) { at = Date.now(); if (n++ < 10) g.desk('shot', `${process.env.OUT}/${label}-${Math.round((at - clicked) / 1000)}s.png`); const v = (await p.run(`(document.querySelector('.cp-view')?.innerText??'').split('\\n').slice(0,8).join(' / ')`).catch(() => '')).slice(0, 120); console.log('   ', ((at - clicked) / 1000).toFixed(0), 's after the click:', v); }
    await ui.wait(150);
  }
  console.log(`== ${label}: click to Java ${java ? ((java - clicked) / 1000).toFixed(1) : '-'} s, click to loaded ${title ? ((title - clicked) / 1000).toFixed(1) : '-'} s; read in all (MB): ${JSON.stringify(Object.fromEntries(Object.entries(total()).map(([k, v]) => [k, Math.round(v)])))}`);
  console.log('helper java:', JSON.stringify(helpers)); console.log('files that Axial had open most often:', JSON.stringify(Object.entries(open).sort((a, b) => b[1] - a[1]).slice(0, 9)));
  // Ended by the player: a killed game makes Axial doubt its files, and the next start reads everything again.
  if (killed) { sh("kill -9 $(pgrep -x java) 2>/dev/null || true"); await ui.wait(8000); known(); return p; }
  await p.click('Stop').catch((e) => console.log('Stop:', e.message.slice(0, 80))); for (let k = 0; k < 40 && sh('pgrep -x java || true'); k++) await ui.wait(500); await ui.wait(12000); known(); return p;
}
// What Axial has written down about its Java.
export const known = () => { for (const d of fs.readdirSync(join(ui.profile, 'runtime')).filter((d) => /stamps\.json$/.test(d))) { const j = JSON.parse(fs.readFileSync(join(ui.profile, 'runtime', d), 'utf8')); console.log(`written down about ${d}: ${j.stamps.length} files and folders, Java's answers: ${j.answers ? j.answers.applied.length + ' sets of options' : 'none'}`); } };
