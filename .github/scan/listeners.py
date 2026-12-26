"""Only reads the files of widely used mods, for one question. Which of them fill a table of their own while resources load, and ask it while models are made? Nothing in the game says which of the two comes first, so an order that changes can leave such a mod with an empty table."""
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
import hashlib, json, re, struct, urllib.request, zipfile
from time import sleep
from scan import parts, read
MANAGER = re.compile(r'L(net/minecraft/server/packs/resources/ResourceManager|net/minecraft/class_3300|net/minecraft/resources/IResourceManager);')
MODELS = re.compile(r'L(net/minecraft/client/resources/model/(ModelBaker|ModelBakery|ModelBakery\$\w+)|net/minecraft/class_(7775|1088|7776)|net/minecraft/client/renderer/model/ModelBakery|net/(minecraftforge|neoforged/neoforge)/client/event/Model\w+(\$\w+)?|net/minecraftforge/client/model/geometry/IGeometryBakingContext|net/neoforged/neoforge/client/model/geometry/IGeometryBakingContext|net/fabricmc/fabric/api/client/model/loading/v1/[\w$]+|net/fabricmc/fabric/api/client/model/[\w$]+);')
# These run after everything was prepared, in both orders.
LAST = re.compile(r'\.(onResourceManagerReload|m_6213_|method_14491|apply|m_5787_|method_18788|func_195410_a|func_212853_a_)$')
CHANGES = re.compile(r'\.(put|add|clear|putAll|addAll|computeIfAbsent|putIfAbsent|remove|register)$')
# On Forge and NeoForge mods also set themselves up beside the first reload.
SETUP = re.compile(r'L\S*/fml/event/lifecycle/(FMLCommonSetupEvent|FMLClientSetupEvent|FMLConstructModEvent|ParallelDispatchEvent|InterMod\w+Event);')
HOLDS = re.compile(r'(Map|Set|List|Collection|Table|Cache|Queue|\[.*);?$')

def reach(starts, methods, stop=None):
    """The fields that some methods read and change within a few steps in the same mod."""
    seen = set(starts); line = list(starts); reads = {}; writes = {}
    for _ in range(7):
        ahead = []
        for m in line:
            uses = methods.get(m, ()); changes = any(op >= 182 and CHANGES.search(n) for op, n, _ in uses)
            for op, name, desc in uses:
                if op in (178, 180):
                    reads.setdefault(name, m[0])
                    if changes and HOLDS.search(desc): writes.setdefault(name, m[0])
                elif op in (179, 181): writes.setdefault(name, m[0])
                elif (name, desc) in methods and (name, desc) not in seen: seen.add((name, desc)); ahead.append((name, desc))
        line = ahead
    return reads, writes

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
    methods = {}; models = set(); mixins = set()
    for n, b in classes.items():
        try: own, uses, _, _ = parts(b)
        except (struct.error, IndexError, TypeError, KeyError): continue
        methods.update(uses)
        # A change by Mixin to the maker of models runs while they are made.
        if b'Lorg/spongepowered/asm/mixin/Mixin;' in b and re.search(rb'(ModelBakery|class_1088|ModelManager|class_1092)', b): mixins.add(own)
    loading = [k for k in methods if MANAGER.search(k[1].split(')')[0]) and not LAST.search(k[0]) and k[0].rsplit('.', 1)[0] not in mixins]
    making = [k for k in methods if MODELS.search(k[1].split(')')[0]) or k[0].rsplit('.', 1)[0] in mixins]
    setup = [k for k in methods if SETUP.search(k[1].split(')')[0])]
    if not making or not loading and not setup: return dict(file=m['file'], sets=m['sets'], both=[], setup=[])
    _, writes = reach(loading, methods); reads, _ = reach(making, methods); _, early = reach(setup, methods)
    # What one object keeps for itself, such as its builder, is not a table that two sides share.
    both = [dict(field=f, filled=writes[f], asked=reads[f]) for f in sorted(writes.keys() & reads.keys()) if not f.endswith('.<init>')]
    table = [dict(field=f, filled=early[f], asked=reads[f]) for f in sorted(early.keys() & reads.keys()) if not early[f].endswith(('.<init>', '.<clinit>'))]
    return dict(file=m['file'], sets=m['sets'], both=both, setup=table)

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
            elif row['both'] or row['setup']: rows.append(row)
    (out / 'listeners.json').write_text(json.dumps(rows, indent=1)); print(len(mods), 'files,', errors, 'not read;', len(rows), 'fill a table while resources load and ask it while models are made')
