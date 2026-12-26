// Uses the window without pause for a while: how long does WebKit's page process live, and what makes it live longer? Linux only.
import { execSync } from 'node:child_process';
import * as ui from './ui.mjs';
import * as st from './stop.mjs';
const sh = (c) => { try { return execSync(c, { shell: '/bin/bash' }).toString().trim(); } catch (e) { return String(e.stdout ?? '').trim(); } };
export const crashes = () => sh("sudo dmesg | grep -E 'segfault at|general protection|invalid opcode' | grep -E 'webkit|javascriptcore|eadedComp|WebKit' | sed -E 's/ip [0-9a-f:]+|sp[: ][0-9a-f]+|likely.*//g' | cut -c1-170").split('\n').filter(Boolean);
export async function use(label, env, { sessions = 4, seconds = 45 } = {}) {
  const lived = []; for (let k = 0; k < sessions; k++) { st.kill(); await ui.wait(2000); const before = crashes().length; let t = Date.now(), end = '';
    try { await ui.start(st.APP, env); const p = await ui.connect(); await p.until(/\S/, 30000); await ui.wait(2500); t = Date.now();
      for (let n = 0; Date.now() - t < seconds * 1000; n++) { await p.click('Discover', { limit: 3000 }).catch(gone); await ui.wait(900); for (const tab of ['Modpacks', 'Shaders', 'Mods']) { await p.click(tab, { limit: 2000 }).catch(gone); await ui.wait(700); }
        for (const y of [600, 1600, 3000, 0]) { await p.run(`(()=>{for(const e of document.querySelectorAll('.cp-view,.cp-view *'))if(e.scrollHeight>e.clientHeight+200&&/auto|scroll/.test(getComputedStyle(e).overflowY)){e.scrollTo({top:${y},behavior:'smooth'});break}return 1})()`); await ui.wait(500); }
        await p.click('Home', { limit: 2000 }).catch(gone); await ui.wait(700); await p.click('Settings', { limit: 2000 }).catch(gone); await ui.wait(700); }
      end = 'lives'; } catch (e) { end = 'gone: ' + e.message.slice(0, 70); }
    const now = crashes(); lived.push(`${((Date.now() - t) / 1000).toFixed(0)} s ${end}${now.length > before ? ' [' + now.slice(before).map((l) => l.replace(/^\[[^\]]*\]\s*/, '')).join('; ') + ']' : ''}`); st.kill(); await ui.wait(2500); const after = crashes().length; if (after > now.length) lived.push('(and a crash when it was ended by force)'); }
  console.log(`== ${label}:`); for (const l of lived) console.log('  ', l); }
const gone = (e) => { if (/session|parse script|crash/i.test(e.message)) throw e; };
/** The step at which the window broke: chosen files of a modpack go into a new instance. */
export async function pack(label, env, times = 8) {
  const g = await import('./play.mjs'); const ends = []; let p; const open = async () => { st.kill(); await ui.wait(2500); await ui.start(st.APP, env); p = await ui.connect(); await p.until(/\S/, 30000); await ui.wait(3500); }; await open();
  for (let k = 0; k < times; k++) { const name = `W${Date.now() % 1e6}`, t = Date.now(); let at = 'new instance'; const before = crashes().length;
    try { const i = await g.create(p, name, 'Fabric', '26.3'); at = 'Discover'; await p.click('Browse Discover', { limit: 5000 }); await ui.wait(2500); await p.click('Modpacks'); await ui.wait(1500); at = 'search'; await p.click('css:.cp-view input[type=search], .cp-view input'); await p.type('Fabulously Optimized'); await ui.wait(3500); at = 'Choose files'; await p.click('Choose files'); await ui.wait(5000); at = 'Add selected'; await p.click('Add selected'); for (const s = Date.now(); Date.now() - s < 90000; ) { await ui.wait(300); await p.run('1'); const q = await p.api('install/queue'); if (!q.active && !q.items.length && Date.now() - s > 3000) break; } at = 'after it'; for (let n = 0; n < 12; n++) { await ui.wait(700); await p.run('1'); } ends.push('lives'); }
    catch (e) { await ui.wait(1500); const now = crashes(); ends.push(`GONE at "${at}" after ${((Date.now() - t) / 1000).toFixed(0)} s: ${e.message.slice(0, 60)}${now.length > before ? ' [' + now.at(-1).replace(/^\[[^\]]*\]\s*/, '') + ']' : ''}`); await open(); } }
  console.log(`== ${label}: ${ends.filter((x) => x === 'lives').length} of ${times} live`); for (const x of ends) if (x !== 'lives') console.log('  ', x); st.kill(); }
/** Is it the lab? The same minute of work in Discover, with and without pictures taken through WebKit's automation. */
export async function pictures(label, how, { sessions = 10, env = {}, first } = {}) {
  const g = await import('./play.mjs'), { join } = await import('node:path'); const ends = []; let shots = 0;
  const shot = async (p) => { shots++; if (how === 'automation') await p.pic('x'); else if (how === 'screen') g.desk('shot', join(ui.OUT, 'x.png')); };
  for (let k = 0; k < sessions; k++) { st.kill(); await ui.wait(2500); const before = crashes().length; let at = 'start', t = Date.now(); let p;
    try { await ui.start(st.APP, env); p = await ui.connect(); await p.until(/\S/, 30000); await ui.wait(3000); t = Date.now();
      for (const [tab, words] of [['Mods', ['ModernFix', 'Lithium', 'Sodium', 'Fabric API']], ['Modpacks', ['Fabulously Optimized', 'Better MC', 'Create']], ['Shaders', ['Complementary', 'BSL']]]) { at = tab; await p.click('Discover'); await ui.wait(1200); await p.click(tab); await ui.wait(1500); await shot(p);
        for (const w of words) { at = `${tab} ${w}`; await p.click('css:.cp-view input[type=search], .cp-view input'); await p.run(`(()=>{const i=[...document.querySelectorAll('.cp-view input')].find(e=>e.offsetWidth);i.select();return 1})()`); await p.key('Backspace'); await p.type(w); await ui.wait(700); await shot(p); await ui.wait(1500); await shot(p); await p.run('1'); }
        at = tab + ' result'; await p.click('css:.cp-view [data-open], .cp-view .cp-row, .cp-view article', { limit: 2000 }).catch((e) => { if (/session/.test(e.message)) throw e; }); await ui.wait(1500); await shot(p); await p.run('1'); }
      ends.push('lives'); } catch (e) { ends.push(`${/session|crash|parse script/.test(e.message) ? 'GONE' : 'lab'} at "${at}" after ${((Date.now() - t) / 1000).toFixed(0)} s: ${e.message.slice(0, 80)}`); }
    const now = crashes(); if (now.length > before) ends.push('   ' + now.slice(before).join('; ')); if (first) break; }
  console.log(`== ${label}: ${ends.filter((x) => x === 'lives').length} of ${sessions} live, ${shots} pictures`); for (const e of ends) if (e !== 'lives') console.log('  ', e); st.kill(); await ui.wait(2500); return ends; }
/** The first minutes of a new player, again and again: where does the window break? */
export async function first(minutes, { env = {}, mods = ['Fabric API', 'Sodium', 'Mod Menu', 'Lithium'], pack = true } = {}) {
  const f = await import('./fresh.mjs'), g = await import('./play.mjs'), m = await import('./keep.mjs'), fs = await import('node:fs'); console.log(sh("lscpu | grep 'Model name' | sed 's/.*: *//'"), sh('uname -r')); const T0 = Date.now(); let n = 0, whole = 0, bad = 0; const { homedir } = await import('node:os');
  while (Date.now() - T0 < minutes * 60000) { n++; const before = crashes().length, t = Date.now(); let at = 'onboarding', p; const say = console.log; const lines = []; console.log = (...a) => { const l = a.map(String).join(' '); lines.push(l); };
    try { p = await f.begin({ mods, vanilla: 'My survival', version: '1.21.1' }); at = 'after the first minutes'; for (let k = 0; k < 6; k++) { await ui.wait(700); await p.run('1'); }
      if (pack) { at = 'pack'; const i = await g.create(p, 'Pack', 'Fabric', '26.3'); await p.click('Browse Discover', { limit: 5000 }); await ui.wait(2500); await p.click('Modpacks'); await ui.wait(1500); await p.click('Clear search', { limit: 1500 }).catch(() => {}); await p.click('css:.cp-view input[type=search], .cp-view input'); await p.type('Fabulously Optimized'); await ui.wait(3500); await p.click('Choose files'); await ui.wait(5000); at = 'pack: Add selected'; await p.click('Add selected'); await ui.wait(1500); await p.pic('x'); await g.queue(p); at = 'pack: after it'; await ui.wait(2500); await p.pic('x'); await p.key('Escape'); await m.go(p, 'Pack'); await ui.wait(2000); await p.pic('x'); await p.run('1'); }
      whole++; } catch (e) { console.log = say; const gone = /session|crash|parse script/.test(e.message); console.log(`${gone ? 'GONE' : 'lab'} run ${n} at "${at}" after ${((Date.now() - t) / 1000).toFixed(0)} s: ${e.message.slice(0, 140)}\n     last: ${lines.slice(-5).map((l) => l.trim().slice(0, 60)).join(' > ')}`); try { g.desk('shot', join0(ui.OUT, `gone-${n}.png`)); } catch {} }
    console.log = say; await ui.wait(1200); const now = crashes(); if (now.length > before) console.log('     system log:', now.slice(before).join('; ')); else if (whole + bad < n) console.log('     system log, last lines:', sh('sudo dmesg | tail -4 | cut -c1-200'), '| app log:', sh(`tail -5 ${ui.appLog} 2>/dev/null | cut -c1-300`)); bad = n - whole; st.kill(); await ui.wait(2500); const later = crashes().length; if (later > now.length) console.log('     (a crash as it was ended by force)');
    for (const d of fs.readdirSync(ui.profile + '/..')) if (/com\.killedoxygen\.axial\./.test(d)) fs.rmSync(ui.profile + '/../' + d, { recursive: true, force: true }); }
  console.log(`== ${n} times the first minutes, ${whole} without a break; ${crashes().length} crashes in the system log`); }
const join0 = (...a) => a.join('/');
/** The bar in the pill at the top moves by a sum of percent and pixels. WebKit computes such a sum in its painting thread from a table that only the main thread may touch. */
export async function water(label, css, { limit = 240, every = 80, times = 3 } = {}) {
  const ends = []; for (let k = 0; k < times; k++) { st.kill(); await ui.wait(2500); const before = crashes().length; let t = Date.now(), end = 'lives';
    try { await ui.start(st.APP, {}); const p = await ui.connect(); await p.until(/\S/, 30000); await ui.wait(3000); if (!k) await p.pic('water-' + label.replace(/\W/g, ''));
      const n = await p.run(`(()=>{const c=${JSON.stringify(css)};if(c){const s=document.createElement('style');s.textContent=c;document.head.append(s)}const all=[...document.querySelectorAll('.cp-status-water')];all.forEach(e=>{e.dataset.on='true'});let k=0;setInterval(()=>{k++;for(const e of all){e.dataset.on='true';e.style.setProperty('--level',(0.1+((k*37)%90)/100).toFixed(2))}},${every});return all.length+' '+getComputedStyle(all[0]).translate})()`); if (!k) console.log('  bars', n);
      t = Date.now(); while (Date.now() - t < limit * 1000) { await ui.wait(1000); await p.run('1'); } } catch (e) { end = `GONE after ${((Date.now() - t) / 1000).toFixed(0)} s: ${e.message.slice(0, 70)}`; }
    await ui.wait(1200); const now = crashes(); ends.push(end + (now.length > before ? '  ' + now.slice(before).map((l) => l.replace(/^\[[^\]]*\]\s*/, '')).join('; ') : '')); }
  st.kill(); console.log(`== ${label}:`); for (const e of ends) console.log('  ', e); }
