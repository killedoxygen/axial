"""The names of the running game for everything that the observer asks for."""
from pathlib import Path
import io, json, re, sys, urllib.request, zipfile

GAMES={'fabric-1.21.1':'intermediary','fabric-1.18.2':'intermediary','neoforge-1.21.1':None,'forge-1.20.1':'srg','forge-1.18.2':'srg','forge-1.16.5':'srg','fabric-1.16.5':'intermediary','fabric-1.19.2':'intermediary','forge-1.19.2':'srg','fabric-1.20.1':'intermediary'}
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

def write(game,wanted,path,cache=None):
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
