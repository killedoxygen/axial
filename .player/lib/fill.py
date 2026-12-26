"""fill.py <game folder> <world folder> <world name> [version number]: what a player leaves behind in a game folder. hash.. see list()"""
import hashlib, json, os, shutil, struct, sys, zipfile, zlib
from pathlib import Path
def png(path, w=640, h=360):
    rows = b''.join(b'\0' + bytes(v for x in range(w) for v in (x % 256, y % 256, 90)) for y in range(h)); chunk = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    path.write_bytes(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))
def servers():
    s = lambda t: struct.pack('>H', len(t.encode())) + t.encode(); tag = lambda n, v: b'\x08' + s(n) + s(v)
    return b'\x0a' + s('') + b'\x09' + s('servers') + b'\x0a' + struct.pack('>i', 2) + b''.join(tag('name', n) + tag('ip', i) + b'\0' for n, i in (('Größe Server', 'play.example.org'), ('Friends', '127.0.0.1:25570'))) + b'\0'
def fill(to, world, name, data=3955):
    to = Path(to)
    for d in 'saves screenshots resourcepacks shaderpacks config logs crash-reports'.split(): (to / d).mkdir(parents=True, exist_ok=True)
    for n in (name, 'Second one'):
        if not (to / 'saves' / n).exists(): shutil.copytree(world, to / 'saves' / n, ignore=shutil.ignore_patterns('session.lock'))
    o = to / 'options.txt'
    if not o.exists(): o.write_text(f'version:{data}\nfov:0.5\nrenderDistance:7\nguiScale:2\nlang:de_de\nonboardAccessibility:false\n', encoding='utf-8')
    png(to / 'screenshots/2026-12-01_12.00.00.png'); (to / 'servers.dat').write_bytes(servers()); (to / 'config/my settings ä.json').write_text('{"a":1}')
    with zipfile.ZipFile(to / 'resourcepacks/Größe Pack.zip', 'w') as z: z.writestr('pack.mcmeta', json.dumps({'pack': {'pack_format': 34, 'min_format': 1, 'max_format': 999, 'description': 'Größe'}}))
    (to / 'logs/latest.log').write_text('old'); (to / 'crash-reports/crash-1.txt').write_text('crash')
def listing(root):
    root = Path(root); out = {}
    for d, ds, fs in os.walk(root):
        for n in sorted(ds + fs):
            p = Path(d) / n; k = p.relative_to(root).as_posix()
            if p.is_symlink(): out[k] = 'link ' + os.readlink(p)
            elif p.is_dir(): out[k] = 'dir'
            else:
                try: out[k] = f'{hashlib.sha256(p.read_bytes()).hexdigest()} {p.stat().st_size} {p.stat().st_mtime_ns}'
                except OSError as e: out[k] = 'unreadable ' + type(e).__name__
    return out
if __name__ == '__main__':
    a = sys.argv[1:]
    if a[0] == 'list': Path(a[1]).write_text(json.dumps({r: listing(r) for r in a[2:]}, ensure_ascii=False, indent=0), encoding='utf-8')
    elif a[0] == 'compare':
        x, y = (json.loads(Path(f).read_text(encoding='utf-8')) for f in a[1:3]); bad = [(r, k, x[r].get(k, '-')[:50], y[r].get(k, '-')[:50]) for r in x for k in {**x[r], **y[r]} if x[r].get(k) != y[r].get(k)]
        print('files', {r: len(v) for r, v in x.items()}, 'different', len(bad)); [print(*b, sep=' | ') for b in bad[:40]]
    else: fill(a[0], a[1], a[2], *a[3:])
