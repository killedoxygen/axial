// node test/run.mjs [file ...]: checks the types of the tests, then bundles and runs them with Node.
import { spawnSync } from 'node:child_process';
import { globSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { build } from 'esbuild';
import { compiler } from '../build.mjs';

process.chdir(path.dirname(import.meta.dirname));
/** @param {string[]} args */
const node = (...args) => spawnSync(process.execPath, args, { stdio: 'inherit' }).status ?? 1;

process.exitCode = node('node_modules/typescript/bin/tsc', '--project', 'test');
if (!process.exitCode) {
  const out = mkdtempSync(path.join(tmpdir(), 'axial-tests-'));
  try {
    const given = process.argv.slice(2);
    await build({
      ...compiler({ capability: 'frontend-test-capability' }),
      entryPoints: given.length ? given : globSync('test/**/*.test.{mjs,ts}'),
      outbase: '.',
      outdir: out,
      outExtension: { '.js': '.mjs' },
      platform: 'node',
      sourcemap: 'inline',
    });
    process.exitCode = node(
      '--experimental-vm-modules',
      '--test',
      '--test-timeout=30000',
      ...globSync('**/*.test.mjs', { cwd: out }).map((file) => path.join(out, file)),
    );
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}
