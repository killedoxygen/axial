// The test feed: node serve.mjs. Prints every request, stops when it is stopped.
import { createReadStream, readFileSync, statSync } from 'node:fs';
import { createServer } from 'node:https';
import { basename, join } from 'node:path';

const here = import.meta.dirname;
const tls = (name) => readFileSync(join(here, 'tls', name));
createServer({ key: tls('server.key'), cert: tls('server.crt') }, (request, response) => {
  const file = join(here, 'feed', basename(new URL(request.url, 'https://localhost').pathname));
  const size = statSync(file, { throwIfNoEntry: false })?.isFile() ? statSync(file).size : null;
  console.log(new Date().toISOString(), request.method, request.url, size ?? 'not found');
  if (size === null) return void response.writeHead(404).end();
  response.writeHead(200, { 'content-length': size });
  createReadStream(file).pipe(response);
}).listen(8443, 'localhost', () => console.log('https://localhost:8443/latest.json'));
