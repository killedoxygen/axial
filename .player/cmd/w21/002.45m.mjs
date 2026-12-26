const { pathToFileURL } = await import('node:url'); const L = (f) => import(pathToFileURL(process.env.PLAYER + '/lib/' + f).href); const ui = await L('ui.mjs'), g = await L('play.mjs'), st = await L('stop.mjs');
const r = await L('round.mjs'), m = await L('keep.mjs'), c = await L('close.mjs'), x = await L('last.mjs'), fs = await import('node:fs'), { join } = await import('node:path');
let name = 'Crash lab', i, v = 1; const sum = []; x.calm(); r.install('packages20'); await r.step('install', async () => { await r.welcome({ signin: false }); await r.p.click('Not now', { limit: 4000 }).catch(() => {}); await ui.wait(1500); });
/** One case; `want` is how many starts and whether the title comes. */
const run = (label, what, count, want, options) => r.step(label, async () => { const o = await x.attempt(name, `1.${v++}`, what, count, options); const says = o.runtimes.map((l) => /true/.test(l)), ok = o.starts.length === want[0] && !!o.title === want[1] && says[0] === true && !says.slice(1).includes(true); sum.push(`${ok ? 'ok ' : 'BAD'} ${label}: ${o.starts.map((s, n) => (says[n] ? 'prepared' : 'normal') + ' ' + s.what).join(' > ')}; title ${o.title ?? 'never'}; wanted ${want.join(', ')}`); console.log('  ', sum.at(-1)); });
const kill = (how) => ({ onStart: async (n, s) => { if (n === 1) { await ui.wait(4000); x.outside(s.pid, how); } } });
await r.step('the instance', async () => { await r.make(name, 'Fabric', '1.21.1'); await r.discover(name, 'Mods'); await g.add(r.p, 'Sodium').catch((e) => console.log(e.message.slice(0, 200))); await r.done(180); i = await g.find(r.p, name); m.known(i); console.log('   mods', r.names(i).join(', ')); });
await run('no crash', null, 0, [1, true]);
await run('a real crash, once', 'native', 1, [2, true]);
await run('a real crash, each time', 'native', 2, [2, false]);
await run('a mod fails, once', 'throw', 1, [2, true]);
for (const how of ui.win ? ['TASKMANAGER'] : ['SIGINT', 'SIGTERM', 'SIGKILL']) await run('ended from outside: ' + how, 'wait', 1, [1, false], kill(how));
await run('ended with Stop', 'wait', 1, [1, false], { onStart: async (n) => { if (n === 1) { await ui.wait(4000); await r.p.click('Stop'); } } });
await run('a crash, then Stop in the second start', 'native', 1, [2, false], { onStart: async (n) => { if (n === 2) { await r.p.click('Stop'); } } });
/** An exit code alone is no crash. */
await run('a mod ends the game with code 1', 'exit', 1, [1, false]);
await r.step('plays afterwards', async () => { const o = await x.attempt(name, `1.${v++}`); sum.push(`afterwards: ${o.starts.map((s) => s.how).join(' > ')}; title ${o.title ?? 'never'}`); });
const L2 = ui.win ? ['NeoForge', '1.21.1', 'neoforge'] : ['Forge', '1.20.1', 'forge'];
await r.step(L2[0], async () => { await r.make(L2[0], L2[0], L2[1]); m.known(await g.find(r.p, L2[0])); });
const second = (label, what, count, want, options = {}) => { const was = name; name = L2[0]; return run(`${L2[0]}: ${label}`, what, count, want, { loader: L2[2], limit: 300, ...options }).finally(() => { name = was; }); };
await second('no crash', null, 0, [1, true]);
await second('a real crash, once', 'native', 1, [2, true]);
await second('a mod fails, once', 'throw', 1, [2, true]);
await second('ended from outside', 'wait', 1, [1, false], kill(ui.win ? 'TASKMANAGER' : 'SIGKILL'));
console.log('\n' + sum.join('\n'));
for (const j of m.games()) try { process.kill(j.pid, 'SIGKILL'); } catch {} st.kill(); process.exit(0);
