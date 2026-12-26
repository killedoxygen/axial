// Opens Axial and writes down what the player sees until everything is quiet, with a picture of every change.
import { execSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
export const sh = (c) => execSync(c, { shell: ui.win ? undefined : '/bin/bash' }).toString().trim();
export async function breakIt(p, name, loader, v, more) {
  await st.make(name, loader, v)(p); for (const t0 = Date.now(); Date.now() - t0 < 200000; await ui.wait(15)) { const q = await p.api('install/queue'); if (/Finaliz/.test(q.active?.progress?.label ?? '')) break; }
  await ui.wait(more); const at = (await p.api('install/queue').catch(() => ({}))).active?.progress?.label; st.kill(); console.log(name, 'ended at', at); await ui.wait(1500);
}
export async function watch(name, limit, quiet = true) {
  const t0 = Date.now(), T = () => ((Date.now() - t0) / 1000).toFixed(1); let p, failed, last = '', old = '', n = 0, ended = 0; const O = process.env.OUT;
  const up = (ui.win ? st.open(0) : ui.start(st.APP, { RUST_LOG: process.env.RUST_LOG ?? 'info' }).then(() => ui.connect())).then((x) => { p = x; console.log(name, T(), 'page reachable'); }, (e) => { failed = e; });
  while (Date.now() - t0 < limit * 1000 && !failed) {
    if (!p) { g.desk('shot', `${O}/x.png`); const h = createHash('sha1').update(readFileSync(`${O}/x.png`)).digest('hex'); if (h !== old && n < 14) { old = h; const f = `${name}-${String(++n).padStart(2, '0')}-${Math.round((Date.now() - t0) / 1000)}s`; sh(ui.win ? `copy /y "${O}\\x.png" "${O}\\${f}.png"` : `cp ${O}/x.png ${O}/${f}.png`); } await ui.wait(700); continue; }
    const s = await p.run(`(()=>{const b=document.querySelector('.cp-boot');return b?('LOADING: '+b.innerText.trim().replace(/\\s+/g,' ')):('PAGE: '+(document.querySelector('.cp-view')?.innerText??'').split('\\n').slice(0,6).join(' / '))})()`).catch((e) => 'none: ' + e.message.slice(0, 60));
    const key = s.replace(/Downloading (assets|libraries)|Preparing Java/, 'Downloading'); if (key !== last) { console.log(name, T(), 's', s.slice(0, 200)); last = key; if (n < 20) await p.pic(`${name}-${String(++n).padStart(2, '0')}-${Math.round((Date.now() - t0) / 1000)}s`); }
    const q = await p.api('install/queue').catch(() => null); if (q && !q.active && !q.items.length && /^PAGE: ./.test(s)) { ended ||= Date.now(); if (Date.now() - ended > 2500) break; } else ended = 0; await ui.wait(250);
  }
  if (failed) console.log(name, T(), failed.message); else console.log(name, 'end', T(), await st.states(p).catch((e) => e.message.slice(0, 100))); return p;
}
export function slow(on) { const dev = sh("lsblk -ndo MAJ:MIN $(lsblk -ndo PKNAME $(findmnt -no SOURCE /) | sed 's|^|/dev/|')"); sh(`sudo mkdir -p /sys/fs/cgroup/slow; echo +io | sudo tee /sys/fs/cgroup/cgroup.subtree_control; echo "${dev} ${on ? 'rbps=60000000 wbps=60000000 riops=120 wiops=120' : 'rbps=max wbps=max riops=max wiops=max'}" | sudo tee /sys/fs/cgroup/slow/io.max; echo ${process.pid} | sudo tee /sys/fs/cgroup/slow/cgroup.procs; sync; echo 3 | sudo tee /proc/sys/vm/drop_caches`); }
