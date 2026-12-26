import { DefaultArtifactClient } from '@actions/artifact';
import { spawn, execFileSync } from 'node:child_process';
import { mkdirSync, readdirSync, readFileSync, statSync, createWriteStream } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
const machine = process.env.INPUT_MACHINE, root = process.cwd(), win = process.platform === 'win32';
const branch = 'check/player', results = join(process.env.RUNNER_TEMP, 'out');
const env = {};
for (const [key, value] of Object.entries(process.env)) if (!/TOKEN|SECRET|ACTIONS_|INPUT_|GITHUB_(ENV|OUTPUT|STATE|PATH|STEP)/i.test(key)) env[key] = value;
const copy = join(process.env.RUNNER_TEMP, 'commands');
execFileSync('git', ['clone', '--quiet', '-c', 'core.autocrlf=false', '--depth=1', '--branch', branch, `https://github.com/${process.env.GITHUB_REPOSITORY}`, copy], { env, stdio: 'inherit' });
const git = (...args) => execFileSync('git', args, { cwd: copy, encoding: 'utf8', env, stdio: ['ignore', 'pipe', 'pipe'] });
const all = (dir) => readdirSync(dir).flatMap((name) => { const path = join(dir, name); return statSync(path).isDirectory() ? all(path) : [path]; });
const client = new DefaultArtifactClient();
let idle = Date.now(), next = 1;
for (;;) {
  let names = [];
  try {
    git('fetch', '--quiet', '--depth=1', 'origin', branch);
    names = git('ls-tree', '--name-only', `FETCH_HEAD:.player/cmd/${machine}`).split('\n');
  } catch (e) { if (!/Not a valid object|not exist/i.test(String(e.stderr))) console.log('poll', String(e.stderr).slice(0, 200)); }
  const name = names.find((one) => Number(one.split('.')[0]) === next);
  if (!name) {
    if (Date.now() - idle > 60 * 60e3) { console.log('nobody asks any more'); break; }
    await wait(2500); continue;
  }
  if (name.endsWith('.end')) { console.log('end'); break; }
  git('reset', '--hard', '--quiet', 'FETCH_HEAD');
  const id = `${machine}-${String(next).padStart(3, '0')}`, out = join(results, id), file = join(copy, '.player/cmd', machine, name);
  mkdirSync(out, { recursive: true });
  const began = Date.now(), log = createWriteStream(join(out, 'out.txt'));
  if (name.endsWith('.fetch')) { // run id, artifact, folder
    const [run, wanted, to] = readFileSync(file, 'utf8').trim().split(/\s+/), [repositoryOwner, repositoryName] = process.env.GITHUB_REPOSITORY.split('/');
    try {
      const findBy = { token: process.env.INPUT_TOKEN, workflowRunId: Number(run), repositoryOwner, repositoryName };
      const { artifact } = await client.getArtifact(wanted, { findBy });
      await client.downloadArtifact(artifact.id, { path: join(root, to), findBy });
      log.write(readdirSync(join(root, to)).join('\n'));
    } catch (e) { log.write('fetch failed: ' + e.message); }
    await new Promise((r) => log.end(r));
    await client.uploadArtifact(id, all(out), out, { retentionDays: 3 }).catch((e) => console.log(e.message));
    next++; idle = Date.now(); continue;
  }
  const [program, ...args] = name.endsWith('.py') ? [win ? 'python' : 'python3', '-X', 'utf8'] : name.endsWith('.ps1') ? ['pwsh', '-NoProfile', '-File'] : name.endsWith('.mjs') ? [process.execPath] : ['bash'];
  const child = spawn(program, [...args, file], { cwd: root, env: { ...env, OUT: out, PLAYER: join(copy, '.player'), PYTHONIOENCODING: 'utf8' }, stdio: ['ignore', 'pipe', 'pipe'] });
  child.stdout.on('data', (d) => log.write(d)); child.stderr.on('data', (d) => log.write(d));
  const limit = Number(name.match(/\.(\d+)m\./)?.[1] ?? 6);
  // Programs that a command leaves running keep its pipes open, so its own exit counts.
  const code = await Promise.race([new Promise((r) => child.on('exit', (c, s) => r(c ?? s))), wait(limit * 60e3).then(() => { win ? spawn('taskkill', ['/T', '/F', '/PID', String(child.pid)]) : child.kill('SIGKILL'); return 'timeout'; })]);
  await wait(300);
  for (const pipe of [child.stdout, child.stderr]) { pipe.removeAllListeners('data'); pipe.resume(); pipe.unref?.(); }
  log.write(`\n[${name} ended ${code} after ${((Date.now() - began) / 1000).toFixed(1)} s]\n`);
  await new Promise((r) => log.end(r));
  for (let n = 0; ; n++) try { await client.uploadArtifact(id, all(out), out, { retentionDays: 3, compressionLevel: 3 }); break; } catch (e) { console.log('upload', e.message); if (n > 3) break; await wait(3000); }
  console.log(id, name, code);
  next++; idle = Date.now();
}
process.exit(0);
