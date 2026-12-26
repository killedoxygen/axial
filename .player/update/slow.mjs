// node slow.mjs <folder of the pair> <bytes per second>: the test feed, at the speed of a real connection.
import { closeSync, openSync, readFileSync, readSync, statSync } from 'node:fs';
import { createServer } from 'node:https';
import { basename, join } from 'node:path';
const [, , here, rate] = process.argv, tls = (n) => readFileSync(join(here, 'tls', n)), step = Math.ceil(Number(rate) / 20);
createServer({ key: tls('server.key'), cert: tls('server.crt') }, async (q, s) => {
  const file = join(here, 'feed', basename(new URL(q.url, 'https://localhost').pathname)), size = statSync(file, { throwIfNoEntry: false })?.isFile() ? statSync(file).size : null;
  console.log(new Date().toISOString(), q.method, q.url, size ?? 'not found'); if (size === null) return void s.writeHead(404).end();
  s.writeHead(200, { 'content-length': size }); const fd = openSync(file, 'r'); let over = false, sent = 0; s.on('close', () => { over = true; });
  while (!over && sent < size) { const b = Buffer.alloc(Math.min(step, size - sent)); readSync(fd, b, 0, b.length, sent); sent += b.length; if (!s.write(b)) await Promise.race([new Promise((ok) => s.once('drain', ok)), new Promise((ok) => s.once('close', ok))]); await new Promise((ok) => setTimeout(ok, 50)); }
  closeSync(fd); console.log('  sent', sent, over ? '(cut off)' : ''); s.end();
}).listen(8443, 'localhost', () => console.log('ready'));
