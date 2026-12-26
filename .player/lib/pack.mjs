// A modpack instance with the player's own files in it: changes it to another version and says what is different.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { join, relative } from 'node:path';
import * as g from './play.mjs';
export const id = 'modrinth:1KVo5zza', V = { new: 'N276l2ON', old: '1MTIwVAi' };
const walk = (r, b = r) => fs.readdirSync(r, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walk(join(r, e.name), b) : [relative(b, join(r, e.name)).replaceAll('\\', '/')]));
export const hash = (f) => { try { return createHash('sha1').update(fs.readFileSync(f)).digest('hex').slice(0, 10); } catch { return 'missing'; } };
export const list = (d, skip = /^logs|axial\.content/) => Object.fromEntries(walk(d).filter((f) => !skip.test(f)).map((f) => [f, hash(join(d, f))]));
export const diff = (a, b) => [...new Set([...Object.keys(a), ...Object.keys(b)])].filter((k) => a[k] !== b[k]).map((k) => `${k} ${a[k] ?? '-'} ${b[k] ?? '-'}`);
export async function change(p, i, v) {
  const plan = await p.api(`content/modpack/files?instance_id=${i.id}&id=${id}&version_id=${v}`); const files = plan.files.filter((f) => !f.installed && f.compatible);
  return p.api('content/modpack/install', 'POST', { instance_id: i.id, canonical_id: id, version_id: v, selected_file_ids: files.map((f) => f.selection_id), include_overrides: false });
}
export const store = process.env.RUNNER_TEMP + '/states.json';
