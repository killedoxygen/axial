"""Only reads the files of widely used mods: which of them change classes while the game loads, and which of those write something down on the way. The sets with the most of them are tried first. Read again for the sets that came later."""
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
import hashlib, io, json, struct, urllib.request, zipfile
from time import sleep
from scan import parts, read, reach

KINDS = {'org/spongepowered/asm/mixin/extensibility/IMixinConfigPlugin': 'mixin plugin', 'org/spongepowered/asm/mixin/transformer/ext/IExtension': 'mixin extension', 'cpw/mods/modlauncher/api/ITransformationService': 'service', 'cpw/mods/modlauncher/api/ITransformer': 'transformer',
    'cpw/mods/modlauncher/serviceapi/ILaunchPluginService': 'launch plugin', 'net/minecraft/launchwrapper/IClassTransformer': 'old transformer', 'net/neoforged/neoforgespi/transformation/ClassProcessor': 'processor', 'net/neoforged/neoforgespi/coremod/ICoreMod': 'core mod', 'java/lang/instrument/ClassFileTransformer': 'agent'}
WORK = {'preApply', 'postApply', 'transform', 'processClass', 'processClassWithFlags', 'export'}
KEEP = {'add', 'put', 'putIfAbsent', 'computeIfAbsent', 'compute', 'merge', 'addAll', 'putAll', 'offer', 'push', 'set', 'incrementAndGet', 'getAndIncrement'}

def look(m):
    for n in range(4):
        try:
            data = urllib.request.urlopen(urllib.request.Request(m['url'], headers={'User-Agent': 'Launcher-compatibility-check/1.0'}), timeout=120).read()
            if hashlib.sha1(data).hexdigest() == m['sha1']: break
        except OSError: sleep(3)
    else: return dict(file=m['file'], sets=m['sets'], error='download')
    classes = {}
    try:
        for name, b in read(data): classes.setdefault(name, b)
        scripts = 'META-INF/coremods.json' in zipfile.ZipFile(io.BytesIO(data)).namelist()
    except (zipfile.BadZipFile, RuntimeError, NotImplementedError): return dict(file=m['file'], sets=m['sets'], error='not readable')
    rows = []; methods = {}; found = []
    for n, b in classes.items():
        if not any(k.encode() in b for k in KINDS): continue
        try: own, had, _, types = parts(b)
        except (struct.error, IndexError, TypeError, KeyError): continue
        kinds = sorted({v for k, v in KINDS.items() if k in types}); mine = [k for k in had if k[0].rsplit('.', 1)[1] in WORK and had[k]]
        if kinds: found.append((own, kinds, mine))
    if any(x[2] for x in found):
        # The helpers of a class changer lie beside it or in the same file.
        near = {x[0].rsplit('/', 2)[0] for x in found}
        for n, b in classes.items():
            if any(n.startswith(p) for p in near):
                try: methods.update(parts(b)[1])
                except (struct.error, IndexError, TypeError, KeyError): pass
    for own, kinds, mine in found:
        reads = set(); writes = set(); keeps = set()
        for k in mine:
            r, w, seen = reach(k, methods); reads |= r; writes |= w
            for s in seen:
                if any(op in (178, 180) for op, _, _ in methods.get(s, ())): keeps |= {name for op, name, _ in methods.get(s, ()) if op in (182, 185) and name.startswith(('java/util/', 'it/unimi/', 'com/google/common/collect/')) and name.rsplit('.', 1)[1] in KEEP}
        rows.append(dict(name=own, kinds=kinds, works=sorted({k[0].rsplit('.', 1)[1] for k in mine}), writes=sorted(writes)[:20], keeps=sorted(keeps)[:12], reads=sorted(reads)[:20] if keeps else []))
    return dict(file=m['file'], sets=m['sets'], scripts=scripts, changers=rows)

if __name__ == '__main__':
    here = Path(__file__).resolve().parent; mods = {}
    for f in sorted((here.parent / 'sweep').glob('*-*.json')):
        for s in json.loads(f.read_text()):
            for m in s['mods']: mods.setdefault(m['sha1'], dict(file=m['file'], url=m['url'], sha1=m['sha1'], sets=[]))['sets'].append(s['id'])
    out = Path('results'); out.mkdir(exist_ok=True); rows = []
    with ProcessPoolExecutor(4) as pool:
        for n, row in enumerate(pool.map(look, mods.values(), chunksize=4)):
            if n % 250 == 0: print(n, 'of', len(mods), flush=True)
            if 'error' in row: print('?', row)
            elif row['changers'] or row['scripts']: rows.append(row)
    (out / 'changers.json').write_text(json.dumps(rows, indent=1))
    print(len(mods), 'files,', len(rows), 'change classes,', sum(any(c['works'] for c in r['changers']) for r in rows), 'with own code for it,', sum(any(c['writes'] or c['keeps'] for c in r['changers']) for r in rows), 'write something down')
