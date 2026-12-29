// node build.mjs                  builds dist, the interface as Axial ships it
// node build.mjs serve [--mock]   serves it for work on it, with the server on port 43430 or with made-up data
import { cp, rm } from 'node:fs/promises';
import { build, context } from 'esbuild';

/** What the app and its tests are compiled with. */
export const compiler = ({ api = '', capability = '', lab = false, mock = false } = {}) => ({
  absWorkingDir: import.meta.dirname,
  bundle: true,
  format: /** @type {const} */ ('esm'),
  alias: {
    react: 'preact/compat',
    'react-dom': 'preact/compat',
    'react/jsx-runtime': 'preact/jsx-runtime',
    'react/jsx-dev-runtime': 'preact/jsx-runtime',
  },
  define: {
    __AXIAL_WEB_API_BASE__: JSON.stringify(api),
    __AXIAL_TEST_API_CAPABILITY__: JSON.stringify(capability),
    __AXIAL_ENABLE_DEV_LAB__: JSON.stringify(lab),
    __AXIAL_MOCK_API__: JSON.stringify(mock),
  },
});

if (import.meta.main) {
  process.chdir(import.meta.dirname);
  const [command, flag] = process.argv.slice(2);
  const serving = command === 'serve';
  const options = {
    ...compiler({
      api: process.env.AXIAL_WEB_API_BASE ?? (serving ? 'http://127.0.0.1:43430' : ''),
      lab: serving,
      mock: flag === '--mock',
    }),
    entryPoints: { app: 'src/main.tsx' },
    outdir: serving ? 'static' : 'dist',
    target: 'es2020',
    splitting: true,
    chunkNames: 'chunks/[hash]',
    external: ['fonts/*', 'worlds-empty-*.svg'],
    logLevel: /** @type {const} */ ('info'),
  };
  if (serving) {
    const server = await context({ ...options, sourcemap: 'inline', write: false });
    await server.serve({
      host: '127.0.0.1',
      port: Number(process.env.PORT ?? 3000),
      servedir: 'static',
      fallback: 'static/index.html',
    });
  } else {
    // A failed build leaves nothing behind that could be packed.
    await rm('dist', { recursive: true, force: true });
    await build({ ...options, minify: true });
    await cp('static', 'dist', { recursive: true });
  }
}
