// The file with Axial's records is damaged in several ways while Axial is closed. What does the player see at the next start?
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import { join } from 'node:path';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
const FILE = 'metadata.sqlite', db = join(ui.profile, FILE), keep = join(process.env.RUNNER_TEMP, 'records.sqlite');
export const files = () => fs.readdirSync(ui.profile).filter((f) => /^metadata/.test(f)).map((f) => `${f} ${fs.statSync(join(ui.profile, f)).size}`).join(', ');
const seen = `[...document.querySelectorAll('[class*=toast],[role=alert],[role=dialog]')].filter(e=>e.offsetWidth).map(e=>e.innerText.replace(/\\s*\\n\\s*/g,' / ')).filter((t,i,a)=>t&&a.indexOf(t)===i).join(' || ')`;
export async function look(label, settle = 6000) {
  const p = await Promise.race([st.open(settle), ui.wait(60000).then(() => null)]).catch((e) => { console.log('  no window:', e.message.slice(0, 200)); return null; });
  g.desk('shot', join(ui.OUT, label + '.png')); console.log(`-- ${label}: ${files()}`); if (!p) return null;
  console.log('  notices:', await p.run(seen).catch((e) => e.message)); console.log('  page:', (await p.text()).replace(/\s*\n\s*/g, ' / ').slice(0, 420));
  console.log('  instances:', await st.states(p).catch((e) => e.message.slice(0, 200))); const c = await p.api('config').catch((e) => ({ e: e.message.slice(0, 100) })), a = await p.api('accounts').catch((e) => ({ e: e.message.slice(0, 100) }));
  console.log('  accounts:', JSON.stringify(a.accounts?.map((x) => x.display_name ?? x.username) ?? a).slice(0, 200), 'onboarding done', c.onboarding_done, 'settings', JSON.stringify(Object.fromEntries(Object.entries(c).filter(([, v]) => ['number', 'string', 'boolean'].includes(typeof v)))).slice(0, 300)); return p;
}
export async function save() { for (let t = 0; t < 4; t++) { st.kill(); await ui.wait(1500); if (!fs.existsSync(db + '-journal')) break; console.log('ended in the middle of a write, once more:', files()); await st.open(20000); } fs.copyFileSync(db, keep); console.log('kept', files()); }
export function restore() { st.kill(); for (const f of fs.readdirSync(ui.profile)) if (/^metadata/.test(f)) fs.rmSync(join(ui.profile, f), { force: true, maxRetries: 10, retryDelay: 300 }); fs.copyFileSync(keep, db); }
export const ways = {
  middle() { const size = fs.statSync(db).size, at = Math.floor(size / 2 / 4096) * 4096, fd = fs.openSync(db, 'r+'); fs.writeSync(fd, Buffer.alloc(32768, 0x5a), 0, Math.min(32768, size - at), at); fs.closeSync(fd); return `${at} of ${size}`; },
  whole() { const size = fs.statSync(db).size; fs.writeFileSync(db, Buffer.alloc(size, 0x5a)); return `all ${size}`; },
  half() { const size = fs.statSync(db).size; fs.truncateSync(db, Math.floor(size / 2)); return `cut to half of ${size}`; },
  zeros() { const size = fs.statSync(db).size; fs.writeFileSync(db, Buffer.alloc(size)); return `all ${size} zero`; },
  empty() { fs.truncateSync(db, 0); return 'empty'; },
  other() { execFileSync(ui.win ? 'python' : 'python3', ['-c', `import sqlite3,sys\nc=sqlite3.connect(sys.argv[1]); c.execute("UPDATE settings_config SET document=json_set(document,'$.from_another_version',1)"); c.commit(); print(c.total_changes)`, db], { stdio: 'inherit' }); return 'healthy, unknown field'; },
};
export async function damage(way, { again = true, play } = {}) {
  restore(); await ui.wait(1500); console.log(`\n==== ${way}: ${ways[way]()}`); const p = await look(way + '-1'); if (p && play) await play(p, way);
  st.kill(); await ui.wait(2500); if (again) await look(way + '-2'); st.kill(); await ui.wait(1500);
}
/** Ends Axial while it puts the records in order, at several moments. */
export async function interrupted(way, moments) {
  for (const ms of moments) { restore(); await ui.wait(1500); ways[way](); const opening = ui.start(st.APP).catch(() => 0); await ui.wait(ms); st.kill(); await opening; await ui.wait(2500); console.log(`\n==== ${way}, ended after ${ms} ms: ${files()}`); await look(`${way}-${ms}`); st.kill(); await ui.wait(1500); }
}
