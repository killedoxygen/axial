// Which parts of the AppImage reach the programs that Axial starts? Names of variables only, never their other contents. Linux only.
import { execSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
export const sh = (c) => { try { return execSync(c, { shell: '/bin/bash', maxBuffer: 1e8, stdio: ['ignore', 'pipe', 'pipe'] }).toString().trim(); } catch (e) { return (String(e.stdout ?? '') + String(e.stderr ?? '')).trim(); } };
export const pids = (re) => sh(`pgrep -f '${re}'`).split('\n').map(Number).filter((x) => x && x !== process.pid && !/^(sh|bash|pgrep)$/.test(comm(x)));
export const comm = (pid) => { try { return readFileSync(`/proc/${pid}/comm`, 'utf8').trim(); } catch { return 'gone'; } };
export function env(pid) { let t; try { t = readFileSync(`/proc/${pid}/environ`, 'utf8'); } catch (e) { return { failed: e.code }; }
  const all = Object.fromEntries(t.split('\0').filter(Boolean).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)])); const pick = (re) => Object.keys(all).filter((k) => re.test(k)).map((k) => `${k}=${all[k]}`);
  return { 'with the package': Object.keys(all).filter((k) => /\.mount_/.test(all[k])), 'LD_LIBRARY_PATH': all.LD_LIBRARY_PATH ?? null, rest: pick(/^(GDK_|GTK_|GIO_|GSETTINGS|QT_|PYTHON|PERL|APPIMAGE$|APPDIR$|ARGV0$|OWD$|TAURI|WEBKIT)/).map((x) => x.slice(0, 90)) }; }
export const libraries = (pid) => { try { return [...new Set(readFileSync(`/proc/${pid}/maps`, 'utf8').split('\n').filter((l) => /\.mount_/.test(l)).map((l) => l.split(/\s+/).pop().replace(/.*\.mount_[^/]*/, '')))]; } catch { return ['?']; } };
export const show = (what, list) => { if (!list.length) console.log(`${what}: does not run`); for (const pid of list.slice(0, 3)) console.log(`${what} ${pid} (${comm(pid)}):`, JSON.stringify(env(pid)), 'libraries from the package:', libraries(pid).length); };
