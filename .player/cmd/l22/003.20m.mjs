const { pathToFileURL } = await import('node:url'); const L = (f) => import(pathToFileURL(process.env.PLAYER + '/lib/' + f).href); const ui = await L('ui.mjs'), g = await L('play.mjs'), st = await L('stop.mjs');
const r = await L('round.mjs'), m = await L('keep.mjs'), c = await L('close.mjs'), x = await L('last.mjs'), fs = await import('node:fs'), { join } = await import('node:path');
let v = 30; x.calm(); r.calm(); r.use(await st.open(4000)); const { execSync, execFileSync } = await import('node:child_process');
const shut = async () => { await r.front(); await ui.wait(500); if (ui.win) execFileSync('python', ['-c', 'import ctypes,time\nu=ctypes.windll.user32\nfor k,f in ((0x12,0),(0x73,0),(0x73,2),(0x12,2)): u.keybd_event(k,0,f,0); time.sleep(.05)']); else execSync('xdotool key alt+F4'); console.log('   the player closes the game window:', await m.gone(20)); await ui.wait(5000); await r.pic('after closing the error page'); await r.say(500); const s = (await m.sessions(r.p).catch(() => [])).at(-1); console.log('   the session:', s?.phase, s?.exit_code, s?.outcome?.kind, s?.outcome?.reason, s?.outcome?.summary); };
const stop = async () => { await r.p.click('Stop'); console.log('   Stop:', await m.gone(20)); await ui.wait(4000); await r.say(400); };
const play = async (i) => { const from = Date.now(); await r.p.click('Launch', { limit: 15000 }); const o = await x.trace(i, { from, limit: 200 }); console.log('   Axial says', x.runtimes(o.starts.length).join(' ; ')); return o; };
const list = ui.win ? [['NeoForge', 'NeoForge', '1.21.1', 'neoforge']] : [['Forge', 'Forge', '1.20.1', 'forge'], ['Neo', 'NeoForge', '1.21.1', 'neoforge']];
for (const [name, loader, version, own] of list) await r.step(`${name}: a mod fails in every prepared start, never in a normal one`, async () => {
  let i = await g.find(r.p, name); if (!i) { await r.make(name, loader, version); i = await g.find(r.p, name); m.known(i); }
  await x.fresh(name, `1.${v++}`, own); x.order('prepared-throw', 99); const all = [];
  for (const end of [shut, shut, stop]) { all.push(...(await play(i)).starts.map((s) => s.how + ' ' + s.what)); await end(); await ui.wait(8000); }
  all.push(...(await play(i)).starts.map((s) => s.how + ' ' + s.what)); await r.p.click('Stop').catch(() => {}); await m.gone(20); console.log(`   ${name}, four times Play: ${all.join(' > ')}`); x.calm();
});
for (const j of m.games()) try { process.kill(j.pid, 'SIGKILL'); } catch {} st.kill(); process.exit(0);
