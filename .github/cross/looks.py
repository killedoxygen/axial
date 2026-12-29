"""Compares what each kind makes of the same files: a list of everything at the title and on the server, new land, an old save, and pictures."""
import gzip, hashlib, os, re, shutil, struct, zlib
from collections import Counter
from pathlib import Path

NUMBERS={1:'>b',2:'>h',3:'>i',4:'>q',5:'>f',6:'>d'}
def nbt(data):
    """Names and values of one file. Rows of numbers stay raw."""
    at=0
    def take(form):
        nonlocal at
        v=struct.unpack_from(form,data,at)[0]; at+=struct.calcsize(form); return v
    def raw(n):
        nonlocal at
        v=data[at:at+n]; at+=n; return v
    def value(kind):
        if kind in NUMBERS:return take(NUMBERS[kind])
        if kind==7:return raw(take('>i'))
        if kind==8:return raw(take('>H')).decode('utf8','replace')
        if kind==9:
            inner=take('>b'); return [value(inner) for _ in range(take('>i'))]
        if kind==11:return raw(4*take('>i'))
        if kind==12:return raw(8*take('>i'))
        found={}
        while (inner:=take('>b')):
            name=value(8); found[name]=value(inner)
        return found
    take('>b'); value(8); return value(10)

def digest(v):
    if isinstance(v,dict):text=b'{'+b','.join(k.encode()+b':'+digest(v[k]) for k in sorted(v))+b'}'
    elif isinstance(v,list):text=b'['+b','.join(map(digest,v))+b']'
    else:text=repr(v).encode()
    return hashlib.blake2b(text,digest_size=8).hexdigest().encode()

def packed(palette,data,low,count):
    """The value at each place, whatever the order of the palette and the width of its numbers."""
    if not data:return [palette[0]]*count if palette else []
    bits=max(low,(len(palette)-1).bit_length()); per=64//bits; mask=(1<<bits)-1; found=[]
    for (v,) in struct.iter_unpack('>Q',data):
        for _ in range(per):found.append(palette[v&mask] if v&mask<len(palette) else '?'); v>>=bits
    return found[:count]

def chunks(region):
    data=region.read_bytes()
    for i in range(1024 if len(data)>=8192 else 0):
        at=int.from_bytes(data[i*4:i*4+3],'big')*4096
        if not at:continue
        size=int.from_bytes(data[at:at+4],'big'); kind=data[at+4]&127; body=data[at+5:at+4+size]
        yield nbt(zlib.decompress(body) if kind==2 else gzip.decompress(body) if kind==1 else body)

def land(world,file):
    """One line for each finished chunk, column by column what a player would find there."""
    rows=[]; name=lambda b:b['Name']+str(sorted(b.get('Properties',{}).items()))
    for region in sorted(world.glob('**/region/*.mca')):
        where=region.relative_to(world).parent.as_posix()
        for c in chunks(region):
            c=c.get('Level',c); status=c.get('Status','').replace('minecraft:','')
            blocks=[]; biomes=[c.get('Biomes')]; light=[]; raw=[]; what=Counter()
            for s in sorted(c.get('sections',c.get('Sections',[])),key=lambda s:s['Y']):
                states=s.get('block_states') or dict(palette=s.get('Palette',[]),data=s.get('BlockStates',b''))
                if states.get('palette'):
                    all_=packed([name(b) for b in states['palette']],states.get('data',b''),4,4096); counts=Counter(all_)
                    if set(counts)!={'minecraft:air[]'}:blocks.append((s['Y'],hashlib.blake2b('|'.join(all_).encode(),digest_size=8).hexdigest())); raw.append(states); what+=counts
                if s.get('biomes'):biomes.append((s['Y'],hashlib.blake2b('|'.join(packed(s['biomes']['palette'],s['biomes'].get('data',b''),1,64)).encode(),digest_size=8).hexdigest()))
                light.append((s['Y'],s.get('BlockLight'),s.get('SkyLight')))
            chest=sorted((digest({k:v for k,v in b.items() if k!='keepPacked'}).decode() for b in c.get('block_entities',c.get('TileEntities',[]))))
            shape=c.get('structures',c.get('Structures',{})); rest=sorted(k for k in c)
            rows.append('\t'.join(map(str,(f'{where} {c["xPos"]} {c["zPos"]}',status,digest(blocks).decode(),digest(biomes).decode(),digest(light).decode(),digest(c.get('Heightmaps',{})).decode(),
                digest({k:({n:v for n,v in x.items() if v!={'id':'INVALID'}} if isinstance(x,dict) else x) for k,x in shape.items()}).decode(),','.join(chest),digest(raw).decode(),sum(n for b,n in what.items() if not b.startswith('minecraft:air')),
                digest(sorted(what.items())).decode(),' '.join(rest)))))
    people=Counter()
    for folder in world.glob('**/entities'):
        for region in folder.glob('*.mca'):
            for c in chunks(region):
                for e in c.get('Entities',[]):people[e.get('id')]+=1
    rows.append('people\t'+str(sorted(people.items())))
    level=nbt(gzip.decompress((world/'level.dat').read_bytes()))
    for k,v in level.get('Data',{}).items():rows.append(f'level {k}\t{digest(v).decode()}')
    for f in sorted((world/'data').glob('*.dat')):rows.append(f'data {f.name}\t{digest(nbt(gzip.decompress(f.read_bytes()))).decode()}')
    with gzip.open(file,'wt',encoding='utf8') as f:f.write('\n'.join(rows)+'\n')
    return len(rows),sum(1 for r in rows if '\tfull\t' in r)

STILL=['gamerule doDaylightCycle false','gamerule doWeatherCycle false','gamerule randomTickSpeed 0','gamerule doMobSpawning false','gamerule doFireTick false','time set 6000','weather clear 1000000']

def main(p,java,plan):
    order=os.environ['ORDER'].split(); steps=lambda *all_:dict(steps=';'.join(all_)); mode=os.environ['MODE']; call=[f'command {c}' for c in STILL]; H=p.HEIGHT
    watched=['-Xlog:class+load:file=OUT.load'] if min(v['java'] for v in p.kinds.values())>8 else []
    def sources(t):
        """Where the classes came from with the observer, to compare with a start without it."""
        file=p.out/f'{t}.load'
        if file.exists():lines=file.read_text(encoding='utf8',errors='replace').splitlines(); file.unlink(); p.emit('classes',tag=t,classes=len(lines),image=sum('shared objects' in l for l in lines))
    tag=lambda kind,n:f'{n}-{kind.replace(":","-")}'; base=lambda kind:kind.split(':')[0]
    def finish(kind,d,name,t):
        # The files that a player keeps, without worlds and logs.
        rows=[f'{f.relative_to(d).as_posix()}\t{p.held(f)}' for f in sorted(d.rglob('*')) if f.is_file() and f.relative_to(d).parts[0] not in('saves','logs','mods','assets','libraries','natives','versions','.fabric')][:4000]
        with gzip.open(p.out/f'{t}.files.gz','wt',encoding='utf8') as f:f.write('\n'.join(rows)+'\n')
        try:rows,full=land(d/'saves'/name,p.out/f'{t}.land.gz'); p.emit('land',tag=t,rows=rows,full=full)
        except Exception as e:p.emit('land',tag=t,error=repr(e))
        for f in (d/'config').rglob('*') if t.startswith('look') else ():
            if f.is_file() and f.stat().st_size<200000:to=p.out/f'{t}.config'/f.relative_to(d/'config'); to.parent.mkdir(parents=True,exist_ok=True); shutil.copy(f,to)
        shutil.rmtree(d/'saves'/name,ignore_errors=True)
    if mode=='before':return ancient(p,java,plan,order,tag,base,steps)
    plain=mode!='crash' and p.world(p.work/'plain',f'level-seed={plan["seed"]}\n',['gamerule doWeatherCycle false','weather clear 1000000',*p.AREA,'save-all flush'],java)
    if mode=='crash':
        # Many short visits, to count how often Java itself breaks.
        empty=p.world(p.work/'debug','level-type=debug_all_block_states\nlevel-seed=1\n',['gamemode creative @a',*STILL,'save-all flush'],java)
        for folder in('region','entities','poi'):shutil.rmtree(empty/folder,ignore_errors=True)
        # As the pictures open it, where Java once broke: everything drawn, many faces at once. The rest of a visit adds nothing.
        count=Counter(); look=dict(renderClouds='"false"' if p.version in('1.20.1','1.21.1') else 'false',entityShadows='false',maxFps=30,overrideWidth=1280,overrideHeight=720); n=0
        while p.time.monotonic()-p.began<plan['crash']*60:
            for i,kind in enumerate(order):
                t=f'{kind}.{n}.{i}'; ok,d,_=p.play(kind,t,'look',dict(debug=empty),steps('join debug',f'sleep {plan["stay"]}','stop'),300,distance=12,env=dict(LP_NO_RAST=None),settings=look)
                count[kind,ok]+=1; shutil.rmtree(d/'saves/debug',ignore_errors=True)
                if ok:
                    for f in p.out.glob(t+'.*'):f.unlink()
            n+=1; p.emit('count',round=n,count=str(sorted(count.items())))
    elif mode=='look':
        # Without the observer: what the optimization does by itself, and the classes that a normal start uses.
        for kind in p.kinds:p.bare(kind)
        studied=p.primed(plain,['gamemode creative @a',*STILL],java)
        for kind in order:
            t=tag(kind,'look'); ok,d,_=p.play(base(kind),t,'look',dict(studied=studied),steps('title','join studied','sleep 3',*call,'server','command kill @e[type=!player]',f'at 3000 {H} 3000 0 30','sleep 8','stop'),900,extra=watched)
            sources(t); finish(kind,d,'studied',t)
        # A save of an older version, which the game converts chunk by chunk.
        before,version='1.15.2' if p.version=='1.16.5' else '1.16.5',p.version
        p.version=before
        try:old=p.world(p.work/'old',f'level-seed={plan["seed"]}\n',['gamerule doWeatherCycle false','weather clear 1000000',*p.AREA,'save-all flush'],java)
        finally:p.version=version
        for kind in order:
            t=tag(kind,'old'); ok,d,_=p.play(base(kind),t,'look',dict(old=old),steps('join old','sleep 3',*call,f'at 0 {H} 0 0 30','sleep 8','stop'),900)
            finish(kind,d,'old',t)
    elif mode=='scene':played(p,java,plan,order,tag,base,steps,finish,plain)
    else:
        studied=p.primed(plain,['gamemode creative @a',*STILL],java); empty=p.world(p.work/'debug','level-type=debug_all_block_states\nlevel-seed=1\n',['gamemode creative @a',*STILL,'save-all flush'],java)
        for folder in('region','entities','poi'):shutil.rmtree(empty/folder,ignore_errors=True)
        raster=dict(LP_NO_RAST=None); look=dict(renderClouds='"false"' if p.version!='1.16.5' and p.version!='1.18.2' else 'false',entityShadows='false',maxFps=30,overrideWidth=1280,overrideHeight=720)
        # Every state stands two blocks from the next. The camera looks straight down from 30 blocks above.
        spots=[f'at {x} 100 {z} 0 90;picture debug-{x}-{z}' for z in range(18,plan.get('debug',330),38) for x in range(30,plan.get('debug',330),66)]
        for kind in order:
            t=tag(kind,'land'); ok,d,_=p.play(base(kind),t,'picture',dict(studied=studied),steps('title','join studied','sleep 3',*call,'command kill @e[type=!player]',f'at 32 {H} 0 0 35','picture land-a',f'at -60 {H} 90 140 20','picture land-b',f'at 100 90 -100 -45 10','picture land-c','screen language','sleep 2','picture language','stop'),900,env=raster,settings=look)
            shutil.rmtree(d/'saves/studied',ignore_errors=True)
            t=tag(kind,'debug'); ok,d,_=p.play(base(kind),t,'picture',dict(debug=empty),steps('join debug','sleep 3',*call,*spots,'reload',*[x.replace('picture debug','picture reloaded') for x in spots[:len(spots)//2]],'title','stop'),2400,distance=12,env=raster,settings=look)
            finish(kind,d,'debug',t)

RASTER=dict(LP_NO_RAST=None)
def played(p,java,plan,order,tag,base,steps,finish,plain):
    """One long visit with many mods: a built scene, F3+T, a resource pack, shaders and other languages while the world is open, then a save of an older version."""
    import scene
    look=dict(renderClouds='"false"' if p.version in('1.20.1','1.21.1') else 'false',entityShadows='false',maxFps=30,overrideWidth=960,overrideHeight=540)
    studied=p.primed(plain,['gamemode creative @a',*STILL],java); file=p.work/'scene.txt'; file.write_text('\n'.join(STILL+scene.commands(p.version)),encoding='utf8')
    near=f'at {scene.X+6} {scene.Y+4} {scene.Z-8} 0 18'
    if scene.tools():
        # Only the tools in their frames, before and after loading everything again with F3+T.
        for kind in order:
            t=tag(kind,'scene'); ok,d,_=p.play(base(kind),t,'scene',dict(studied=studied),steps('join studied','sleep 3',near,'command kill @e[type=!player]',f'file {file.as_posix()}','sleep 6',*scene.spots('first'),'reload',*scene.spots('reloaded'),'stop'),1500,env=RASTER,settings=look,variant=kind.split(':')[1:])
            finish(kind,d,'studied',t)
        return
    before,version='1.15.2' if p.version=='1.16.5' else '1.16.5',p.version; p.version=before
    try:old=p.world(p.work/'old',f'level-seed={plan["seed"]}\n',['gamerule doWeatherCycle false','weather clear 1000000',*p.AREA,'save-all flush'],java)
    finally:p.version=version
    H=p.HEIGHT
    for kind in order:
        t=tag(kind,'scene'); ok,d,_=p.play(base(kind),t,'scene',dict(studied=studied),steps('join studied','sleep 3',near,'command kill @e[type=!player]',f'file {file.as_posix()}','sleep 6',*scene.spots('first'),'title',
            'reload',*scene.spots('reloaded'),'reload',*scene.spots('again'),'digest reloaded','pack look on',*scene.spots('pack'),'digest pack','shader on',*scene.spots('shader'),'reload',*scene.spots('shader-reloaded'),'shader off','pack look off',*scene.spots('plain'),
            'language ja_jp','screen language','sleep 2','picture japanese','language ar_sa','screen language','sleep 2','picture arabic','language de_de','digest german','screen language','sleep 2','picture german','stop'),2400,env=RASTER,settings=look,variant=kind.split(':')[1:])
        finish(kind,d,'studied',t)
        t=tag(kind,'old'); ok,d,_=p.play(base(kind),t,'scene',dict(old=old),steps('join old','sleep 3',*[f'command {c}' for c in STILL],'command kill @e[type=!player]',f'at 0 {H} 0 0 30','sleep 8','picture old-a',f'at -60 {H} 90 140 20','picture old-b','stop'),900,env=RASTER,settings=look,variant=kind.split(':')[1:])
        finish(kind,d,'old',t)

def ancient(p,java,plan,order,tag,base,steps):
    """The same for 1.7.10 and 1.12.2, in a world of their own server."""
    import scene
    rules=['gamerule doDaylightCycle false','gamerule doWeatherCycle false','gamerule randomTickSpeed 0','gamerule doMobSpawning false','gamerule doFireTick false','time set 6000','weather clear 1000000']
    world=p.world(p.work/'plain','level-seed=22\ngamemode=1\ndifficulty=0\nspawn-monsters=false\nspawn-animals=false\n',[*rules,'save-all'],java); file=p.work/'scene.txt'; file.write_text('\n'.join(rules+scene.before(p.version)),encoding='utf8')
    near=f'at {scene.X+6} {scene.Y+4} {scene.Z-8} 0 18'
    if plan.get('props'):
        # Only a visit, with switches that make a mod tell what it does.
        for kind in order:
            t=tag(kind,'told'); ok,d,_=p.play(base(kind),t,'before',dict(studied=world),steps('join studied','sleep 15','stop'),400,extra=plan['props'].split(),variant=kind.split(':')[1:]); shutil.rmtree(d/'saves/studied',ignore_errors=True)
        return
    for kind in order:
        t=tag(kind,'before'); ok,d,_=p.play(base(kind),t,'before',dict(studied=world),steps('join studied',near,f'file {file.as_posix()}',f'file {file.as_posix()}','sleep 6',*scene.spots('first'),f'at 0 130 0 0 30','picture land-a','at -200 130 200 140 20','picture land-b',
            'reload',near,*scene.spots('reloaded'),'language de_de',near,*scene.spots('german'),'stop'),1500,env=RASTER,variant=kind.split(':')[1:])
        shutil.rmtree(d/'saves/studied',ignore_errors=True)
