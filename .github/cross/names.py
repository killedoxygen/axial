"""The names of the running game for everything that the observer asks for."""
from pathlib import Path
import io, json, re, sys, urllib.request, zipfile

GAMES={'fabric-1.21.1':'intermediary','fabric-1.18.2':'intermediary','neoforge-1.21.1':None,'forge-1.20.1':'srg','forge-1.18.2':'srg','forge-1.16.5':'srg','fabric-1.16.5':'intermediary','fabric-1.19.2':'intermediary','forge-1.19.2':'srg','fabric-1.20.1':'intermediary','vanilla-1.21.1':'short','vanilla-1.20.1':'short','vanilla-1.16.5':'short','vanilla-1.12.2':'old','vanilla-1.8.9':'old','vanilla-26.4.1':'open','fabric-26.4.1':'open','neoforge-26.4.1':'open'}
PRIMITIVE=dict(void='V',boolean='Z',byte='B',char='C',short='S',int='I',long='J',float='F',double='D')

def get(url):return urllib.request.urlopen(urllib.request.Request(url,headers={'User-Agent':'compatibility-check/1.0'}),timeout=60).read()

def official(text):
    """Class -> (short name, {field: short}, [(method, argument types, result, short)])"""
    classes={}; own=None
    for line in text.splitlines():
        if line.startswith('#') or not line.strip():continue
        if line[0]!=' ':
            name,short=line.rstrip(':').split(' -> '); own=classes[name]=(short,{},[])
        elif line.lstrip()[0]!='#':
            left,short=line.strip().split(' -> ')
            m=re.match(r'(?:\d+:\d+:)?(\S+) ([^\s(]+)\((.*?)\)',left)
            if m:own[2].append((m[2],m[3].split(',') if m[3] else [],m[1],short))
            else:
                kind,name=left.split(' '); own[1][name]=(short,kind)
    return classes

def tsrg(text):
    fields={}; methods={}; names={}; own=None
    for line in text.splitlines():
        if line.startswith('tsrg2') or line.startswith('\t\t'):continue
        p=line.split()
        if line[0]!='\t':own=p[0]; names[own]=p[1]
        elif len(p)>2 and p[1].startswith('('):methods[own,p[0],p[1]]=p[2]
        else:fields[own,p[0]]=p[1]
    return names,fields,methods

def tiny(text):
    fields={}; methods={}; names={}; own=None
    for line in text.splitlines():
        p=line.split('\t')
        if p[0]=='c':own=p[1]; names[own]=p[2]
        elif p[:2]==['','f']:fields[own,p[3]]=p[4]
        elif p[:2]==['','m']:methods[own,p[3],p[2]]=p[4]
    return names,fields,methods

class Names:
    def __init__(self,game,cache=None):
        version=game.split('-')[1]; kind=GAMES[game]
        def load(name,make):
            if cache and (cache/name).exists():return (cache/name).read_text(encoding='utf8')
            return make()
        def mojang():
            row=next(v for v in json.loads(get('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'))['versions'] if v['id']==version)
            return get(json.loads(get(row['url']))['downloads']['client_mappings']['url']).decode()
        self.classes=official(load(version+'.client.txt',mojang)); self.kind=kind; self.version=version
        self.names={}; self.fields={}; self.methods={}
        if kind=='srg':
            self.names,self.fields,self.methods=tsrg(load(version+'.tsrg',lambda:zipfile.ZipFile(io.BytesIO(get(f'https://maven.minecraftforge.net/de/oceanlabs/mcp/mcp_config/{version}/mcp_config-{version}.zip'))).read('config/joined.tsrg').decode()))
            # Forge took over the class names of Mojang with 1.17.
            if version!='1.16.5':self.names={}
        elif kind=='short':self.names={own[0].replace('.','/'):own[0].replace('.','/') for own in self.classes.values()}
        elif kind:
            self.names,self.fields,self.methods=tiny(load('mappings/mappings.tiny',lambda:zipfile.ZipFile(io.BytesIO(get(f'https://maven.fabricmc.net/net/fabricmc/intermediary/{version}/intermediary-{version}-v2.jar'))).read('mappings/mappings.tiny').decode()))
    def type(self,name):
        base=name.rstrip('[]')
        if base not in self.classes:return name
        return self.names.get(self.classes[base][0].replace('.','/'),base).replace('/','.')+name[len(base):]
    def descriptor(self,name):
        dims=name.count('[]'); base=name.replace('[]','')
        if base in PRIMITIVE:text=PRIMITIVE[base]
        else:text='L'+(self.classes[base][0] if base in self.classes else base).replace('.','/')+';'
        return '['*dims+text
    def lines(self,name):
        short,fields,methods=self.classes[name]; key=short.replace('.','/')
        yield 'C',name,self.type(name)
        for field,(own,kind) in fields.items():
            yield 'F',field,field if not self.kind else self.fields.get((key,own),own)
        for method,types,result,own in methods:
            if method.startswith('<') or method.startswith('lambda$'):continue
            desc='('+''.join(map(self.descriptor,types))+')'+self.descriptor(result)
            yield 'M',method,','.join(map(self.type,types)),self.type(result),method if not self.kind else self.methods.get((key,own,desc)) or self.inherited(method,own,desc)
    def inherited(self,method,own,desc):
        """The tables name a method only where it is declared first."""
        if not hasattr(self,'known'):
            self.known={}
            for short,_,methods in self.classes.values():
                key=short.replace('.','/')
                for m,types,result,o in methods:
                    d='('+''.join(map(self.descriptor,types))+')'+self.descriptor(result); found=self.methods.get((key,o,d))
                    if found:self.known.setdefault((m,o,d),set()).add(found)
        found=self.known.get((method,own,desc),())
        return next(iter(found)) if len(found)==1 else own

def members(b):
    """Fields and methods of one class file."""
    import struct
    n=struct.unpack_from('>H',b,8)[0]; at=10; pool=[None]*n; i=1
    while i<n:
        t=b[at]
        if t==1:l=struct.unpack_from('>H',b,at+1)[0]; pool[i]=b[at+3:at+3+l].decode('utf8','replace'); at+=3+l
        else:at+={5:9,6:9,7:3,8:3,16:3,19:3,20:3,15:4}.get(t,5); i+=t in(5,6)
        i+=1
    def u2():
        nonlocal at
        v=struct.unpack_from('>H',b,at)[0]; at+=2; return v
    at+=6; k=u2(); at+=2*k
    for what in'FM':
        for _ in range(u2()):
            u2(); name,desc=pool[u2()],pool[u2()]
            for _ in range(u2()):u2(); l=struct.unpack_from('>I',b,at)[0]; at+=4+l
            yield what,name,desc
def spelled(desc):
    """The types of a descriptor as Java names them, and [] behind a row of them."""
    short={v:k for k,v in PRIMITIVE.items()}; found=[]
    for dims,one,name in re.findall(r'(\[*)(?:L([^;]+);|([A-Z]))',desc.replace('(','').replace(')','')):found.append((one.replace('/','.') or short[name])+'[]'*len(dims))
    return found
def unhidden(version,wanted,path):
    """A game that keeps its names tells them itself."""
    row=next(v for v in json.loads(get('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'))['versions'] if v['id']==version); z=zipfile.ZipFile(io.BytesIO(get(json.loads(get(row['url']))['downloads']['client']['url']))); rows=[]; there=set(z.namelist())
    for name in wanted:
        file=name.replace('.','/')+'.class'
        if file not in there:continue
        rows.append(('C',name,name))
        for what,own,desc in members(z.read(file)):
            if own.startswith(('<','lambda$')):continue
            if what=='F':rows.append(('F',own,own))
            else:types=spelled(desc); rows.append(('M',own,','.join(types[:-1]),types[-1],own))
    path.write_text('\n'.join('\t'.join(r) for r in rows)+'\n',encoding='utf8')

# Mojang gave out no names before 1.14. What the flight needs, under the names that it has later, by the numbers that Forge gave to it.
OLD={'client/Minecraft':'Minecraft instance=field_71432_P screen=field_71462_r level=field_71441_e player=field_71439_g singleplayerServer=field_71437_Z frameTimer=field_181542_y levelRenderer=field_71438_f launchIntegratedServer=func_71371_a execute=func_152344_a',
 'server/MinecraftServer':'MinecraftServer tickCount=field_71315_w tickTimes=field_71311_j execute=func_152344_a','util/FrameTimer':'FrameTimer loggedTimes=field_181752_a logEnd=field_181755_d',
 'client/multiplayer/WorldClient':'ClientLevel chunks=field_73033_b','client/multiplayer/ChunkProviderClient':'ClientChunkCache loaded=field_73237_c,field_73236_b','client/renderer/RenderGlobal':'LevelRenderer chunksToUpdate=field_175009_l getChunkStatistics=func_72735_c',
 'entity/Entity':'Entity yRot=field_70177_z xRot=field_70125_A setPos=func_70107_b setDeltaMovement=func_70016_h blockPosition=func_180425_c','entity/player/EntityPlayer':'Player abilities=field_71075_bZ','entity/player/PlayerCapabilities':'Abilities mayfly=field_75101_c flying=field_75100_b',
 'client/gui/GuiMainMenu':'TitleScreen','util/EnumFacing':'Direction','world/World':'Level getBiome=func_180494_b','world/biome/Biome':'Biome name=field_76791_y','world/biome/BiomeGenBase':'Biome name=field_76791_y'}
def numbered(version):
    """Class -> (short name, {number: (short name, descriptor or None)})"""
    new=version=='1.12.2'; base='https://maven.minecraftforge.net/de/oceanlabs/mcp/'; z=zipfile.ZipFile(io.BytesIO(get(base+(f'mcp_config/{version}/mcp_config-{version}.zip' if new else f'mcp/{version}/mcp-{version}-srg.zip')))); found={}; own=None
    for line in z.read('config/joined.tsrg' if new else 'joined.srg').decode().splitlines():
        p=line.split()
        if new and line[0]!='\t':own=found[p[1]]=(p[0],{})
        elif new:own[1][p[-1]]=(p[0],p[1] if len(p)>2 else None)
        elif p[0]=='CL:':found[p[2]]=(p[1],{})
        elif p[0] in('FD:','MD:'):
            own,name=p[-1 if p[0]=='FD:' else 3].rsplit('/',1)
            if own in found:found[own][1][name]=(p[1].rsplit('/',1)[1],p[2] if p[0]=='MD:' else None)
    return found
def numbers(version,path):
    found=numbered(version); rows=[]
    for own,text in OLD.items():
        if 'net/minecraft/'+own not in found:continue
        short,members=found['net/minecraft/'+own]; own,*asked=text.split(); rows.append(('C',own,short.replace('/','.')))
        for name,ids in(a.split('=') for a in asked):
            now,desc=next(members[i] for i in ids.split(',') if i in members)
            if desc:types=spelled(desc); rows.append(('M',name,','.join(types[:-1]),types[-1],now))
            else:rows.append(('F',name,now))
    path.write_text('\n'.join('\t'.join(r) for r in rows)+'\n',encoding='utf8')

def write(game,wanted,path,cache=None):
    if GAMES[game]=='old':return numbers(game.split('-')[1],path)
    if GAMES[game]=='open':return unhidden(game.split('-')[1],wanted,path)
    names=Names(game,cache); short={}
    for full in names.classes:short.setdefault(full.rsplit('.',1)[1],[]).append(full)
    rows=[]
    for name in wanted:
        for full in ([name] if name in names.classes else short.get(name,[])):rows+=['\t'.join(row) for row in names.lines(full)]
    path.write_text('\n'.join(rows)+'\n',encoding='utf8'); return names

if __name__=='__main__':
    # A look at the original names: version, class, part of a member.
    cache=Path(sys.argv[1])
    for game in GAMES:
        if sys.argv[2] not in game:continue
        names=Names(game,cache); print('==',game)
        for full in names.classes:
            if re.search(sys.argv[3],full):
                for row in names.lines(full):
                    if row[0]=='C' or len(sys.argv)<5 or re.search(sys.argv[4],row[1]):print('  '*(row[0]!='C')+' '.join(row))
