"""Only reads the files of widely used mods, for two questions. Which of them answer an early step of the first loading (shaders, sounds) and also one that now comes later (the messages between mods, the end of loading), and what do both touch? And which make a lambda whose target needs a mod that may be missing, and catch the error where they make it?"""
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
import hashlib, io, json, re, struct, urllib.request, zipfile
from time import sleep

EARLY = ('RegisterShadersEvent', 'SoundEngineLoadEvent', 'SoundLoadEvent', 'CoreShaderRegistrationCallback')
LATE = ('FMLLoadCompleteEvent', 'InterModEnqueueEvent', 'InterModProcessEvent')
CAUGHT = ('java/lang/NoClassDefFoundError', 'java/lang/LinkageError', 'java/lang/Error', 'java/lang/Throwable', 'java/lang/BootstrapMethodError', 'java/lang/IncompatibleClassChangeError', 'java/lang/ExceptionInInitializerError')
GIVEN = tuple('java/ javax/ jdk/ sun/ com/sun/ net/minecraft/ com/mojang/ net/minecraftforge/ net/neoforged/ net/fabricmc/ org/quiltmc/ org/spongepowered/ com/google/ org/apache/ org/slf4j/ it/unimi/ org/joml/ org/lwjgl/ io/netty/ org/objectweb/ com/llamalad7/ cpw/mods/ org/jetbrains/ org/intellij/ oshi/ paulscode/ com/electronwill/ javassist/ org/w3c/ org/xml/ com/ibm/ org/checkerframework/ com/jcraft/ org/openjdk/ net/java/ '.split())

def parts(b):
    """Every method of a class: its name, its descriptor and the members it uses."""
    p = 10; n, = struct.unpack_from('>H', b, 8); c = [None] * n; i = 1
    while i < n:
        t = b[p]
        if t == 1: l, = struct.unpack_from('>H', b, p + 1); c[i] = b[p + 3:p + 3 + l].decode('utf8', 'replace'); p += 3 + l
        elif t in (3, 4, 9, 10, 11, 12, 17, 18): c[i] = (t,) + struct.unpack_from('>HH', b, p + 1); p += 5
        elif t in (5, 6): p += 9; i += 1
        elif t == 15: c[i] = (t, b[p + 1], struct.unpack_from('>H', b, p + 2)[0]); p += 4
        else: c[i] = (t,) + struct.unpack_from('>H', b, p + 1); p += 3
        i += 1
    def ref(i):
        r = c[i]; nt = c[r[2]]; return c[c[r[1]][1]] + '.' + c[nt[1]], c[nt[2]]
    own = c[c[struct.unpack_from('>H', b, p + 2)[0]][1]]; p += 6; k, = struct.unpack_from('>H', b, p); p += 2 + 2 * k
    def attrs(p):
        n, = struct.unpack_from('>H', b, p); p += 2; out = []
        for _ in range(n): a, l = struct.unpack_from('>HI', b, p); out.append((c[a], p + 6, l)); p += 6 + l
        return out, p
    methods = []; boots = []
    for what in 'fm':
        n, = struct.unpack_from('>H', b, p); p += 2
        for _ in range(n):
            _, nm, ds = struct.unpack_from('>HHH', b, p); at, p = attrs(p + 6)
            if what == 'm': methods.append((c[nm], c[ds], next(((o, l) for a, o, l in at if a == 'Code'), None)))
    at, _ = attrs(p)
    for a, o, l in at:
        if a == 'BootstrapMethods':
            n, = struct.unpack_from('>H', b, o); q = o + 2
            for _ in range(n):
                _, k = struct.unpack_from('>HH', b, q); boots.append(struct.unpack_from(f'>{k}H', b, q + 4)); q += 4 + 2 * k
    sizes = {**{x: 2 for x in [16, 18, *range(21, 26), *range(54, 59), 169, 188]}, **{x: 3 for x in [17, 19, 20, 132, *range(153, 169), *range(178, 185), 187, 189, 192, 193, 198, 199]}, 185: 5, 186: 5, 197: 4, 200: 5, 201: 5}
    out = {}; made = []; types = {c[x[1]] for x in c if isinstance(x, tuple) and x[0] == 7}
    for nm, ds, code in methods:
        uses = []
        if code:
            size, = struct.unpack_from('>I', b, code[0] + 4); s = q = code[0] + 8; e = s + size; k, = struct.unpack_from('>H', b, e)
            tries = [(lo, hi, c[c[kind][1]]) for lo, hi, _, kind in (struct.unpack_from('>4H', b, e + 2 + 8 * x) for x in range(k)) if kind and c[c[kind][1]] in CAUGHT]
            while q < e:
                op = b[q]
                if op in (170, 171):
                    at = s + (q - s) // 4 * 4 + 4
                    if op == 170: lo, hi = struct.unpack_from('>ii', b, at + 4); q = at + 12 + 4 * (hi - lo + 1)
                    else: k, = struct.unpack_from('>i', b, at + 4); q = at + 8 + 8 * k
                    continue
                if op == 196: q += 6 if b[q + 1] == 132 else 4; continue
                if op == 186 and tries:
                    for a in boots[c[struct.unpack_from('>H', b, q + 1)[0]][1]][:]:
                        if isinstance(c[a], tuple) and c[a][0] == 15: made.append((nm, q - s, [k for lo, hi, k in tries if lo <= q - s < hi], *ref(c[a][2])))
                if 178 <= op <= 185: uses.append((op, *ref(struct.unpack_from('>H', b, q + 1)[0])))
                elif op == 186:
                    # The method behind a lambda.
                    for a in boots[c[struct.unpack_from('>H', b, q + 1)[0]][1]]:
                        if isinstance(c[a], tuple) and c[a][0] == 15: uses.append((184, *ref(c[a][2])))
                q += sizes.get(op, 1)
        out[own + '.' + nm, ds] = uses
    return own, out, made, types

def read(data, deep=0):
    z = zipfile.ZipFile(io.BytesIO(data))
    for n in z.namelist():
        if n.endswith('.class') and not n.startswith('META-INF'): yield n[:-6], z.read(n)
        elif n.endswith('.jar') and deep < 2:
            try: yield from read(z.read(n), deep + 1)
            except zipfile.BadZipFile: pass

def reach(start, methods):
    """What a method does within a few steps in the same mod: the fields it reads and those it changes or hands on."""
    seen = {start}; line = [start]; reads = set(); writes = set()
    for _ in range(6):
        ahead = []
        for m in line:
            for op, name, desc in methods.get(m, ()):
                if op in (178, 180): reads.add(name)
                elif op in (179, 181): writes.add(name)
                elif (name, desc) in methods and (name, desc) not in seen: seen.add((name, desc)); ahead.append((name, desc))
        line = ahead
    return reads, writes, seen

def named(desc): return re.findall(r'L([^;]+);', desc)

def guarded(classes):
    """Lambdas made where a missing class is caught, and what their target needs that is not in this file."""
    rows = []; known = {}
    def read_(n):
        if n not in known:
            try: known[n] = parts(classes[n])
            except (struct.error, IndexError, TypeError, KeyError): known[n] = (n, {}, [], set())
        return known[n]
    away = lambda names: sorted({n.lstrip('[').removeprefix('L').rstrip(';') for n in names if n and not re.fullmatch(r'\[+[A-Z]', n)} - classes.keys() - {n for n in names if n.startswith(GIVEN) or n.startswith('[')})
    for n, b in classes.items():
        if b'LambdaMetafactory' not in b or not any(e.encode() in b for e in CAUGHT): continue
        for method, at, caught, target, desc in read_(n)[2]:
            if not caught: continue
            owner = target.rsplit('.', 1)[0]; needs = named(desc)
            # The class that makes the lambda stands already. Any other one has to stand for the original.
            if owner != n and owner in classes: needs += sorted(read_(owner)[3])
            gone = [x for x in away(needs) if not x.startswith(GIVEN)]
            if gone: rows.append(dict(at=f'{n}.{method}', caught=sorted(set(caught)), target=target + desc, needs=gone[:8]))
    return rows

def look(m):
    for n in range(4):
        try:
            data = urllib.request.urlopen(urllib.request.Request(m['url'], headers={'User-Agent': 'Launcher-compatibility-check/1.0'}), timeout=120).read()
            if hashlib.sha1(data).hexdigest() == m['sha1']: break
        except OSError: sleep(3)
    else: return dict(file=m['file'], error='download')
    classes = {}
    try:
        for name, b in read(data): classes.setdefault(name, b)
    except (zipfile.BadZipFile, RuntimeError, NotImplementedError): return dict(file=m['file'], error='not readable')
    row = dict(file=m['file'], sets=m['sets'], guarded=guarded(classes))
    if any(e.encode() in b for b in classes.values() for e in EARLY):
        methods = {}; early = []; late = []
        for b in classes.values():
            try: methods.update(parts(b)[1])
            except (struct.error, IndexError, TypeError, KeyError): continue
        for (name, desc) in methods:
            takes = desc.split(')')[0]
            if any(e + ';' in takes for e in EARLY): early.append((name, desc))
            if any(e + ';' in takes for e in LATE): late.append((name, desc))
            if any(n.split('.')[0].endswith('CoreShaderRegistrationCallback') for _, n, _ in methods[name, desc]): early.append((name, desc))
        a = [reach(e, methods) for e in early]; z = [reach(l, methods) for l in late]
        first = set().union(*(x[0] | x[1] for x in a)); after = set().union(*(x[0] | x[1] for x in z)); changed = set().union(*(x[1] for x in z))
        # A list or a map is read before something is put into it, so reading counts on the later side too.
        row.update(early=sorted({e[0] for e in early}), late=sorted({l[0] + ' ' + next(e for e in LATE if e in l[1]) for l in late}), both=sorted((f + (' WRITTEN LATER' if f in changed else '')) for f in first & after)[:60])
    return row

if __name__ == '__main__':
    here = Path(__file__).resolve().parent; mods = {}
    for f in sorted((here.parent / 'sweep').glob('*-*.json')):
        for s in json.loads(f.read_text()):
            for m in s['mods']: mods.setdefault(m['sha1'], dict(file=m['file'], url=m['url'], sha1=m['sha1'], sets=[]))['sets'].append(s['id'])
    out = Path('results'); out.mkdir(exist_ok=True); rows = []; errors = 0
    with ProcessPoolExecutor(4) as pool:
        for n, row in enumerate(pool.map(look, mods.values(), chunksize=4)):
            if n % 250 == 0: print(n, 'of', len(mods), flush=True)
            if 'error' in row: errors += 1; print('?', row)
            elif row['guarded'] or row.get('early'): rows.append(row)
    (out / 'scan.json').write_text(json.dumps(rows, indent=1))
    print(len(mods), 'files,', errors, 'not read;', sum(bool(r.get('early')) for r in rows), 'answer an early step;', sum(bool(r.get('early') and r.get('late')) for r in rows), 'also a later one;', sum(bool(r['guarded']) for r in rows), 'catch a missing class around a lambda')
