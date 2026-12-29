from pathlib import Path
import gzip
import os
import json
import hashlib
import time
import struct
import urllib.request
import urllib.error
from urllib.parse import urlparse

def download(url):
    for attempt in range(3):
        try:
            request=urllib.request.Request(url,headers={'User-Agent':'Launcher-compatibility-check/1.0'})
            with urllib.request.urlopen(request,timeout=35) as response:
                return response.read(1<<30)
        except OSError as err:
            if attempt==2 or getattr(err,'code',0)==404:raise
            time.sleep(3)

def mods(case,folder,emit):
    chosen=os.environ.get('WITHOUT','')
    if chosen.startswith('whole='):return
    if chosen.startswith('set='):os.environ.update(WITHOUT='',HEAVY='1',PACK=chosen[4:]); return some(chosen[4:],folder,emit)
    pack=json.loads(Path(__file__).with_name('packs.json').read_text()).get(chosen[5:] if chosen.startswith('pack=') else case,{})
    if chosen.startswith('pack='):os.environ['WITHOUT']=''; os.environ['HEAVY']='1'; os.environ['PACK']=chosen[5:]
    pack={name:digest for name,digest in pack.items() if not any(part and part in name.lower() for part in os.environ.get('WITHOUT','').split(' '))}
    if not pack:return
    folder.mkdir()
    for name,digest in pack.items():
        try:
            data=json.loads(download('https://api.modrinth.com/v2/version_file/'+digest+'?algorithm=sha1'))
            url=next(f['url'] for f in data['files'] if f['hashes']['sha1']==digest)
            assert urlparse(url).hostname=='cdn.modrinth.com' and url.startswith('https://')
            body=download(url)
            assert hashlib.sha1(body).hexdigest()==digest
            (folder/name).write_bytes(body)
        except Exception as e:
            emit('mod_unavailable',name=name,sha1=digest,error=type(e).__name__,status=getattr(e,'code',None))
        time.sleep(.45)
    emit('mods',verified=sorted(p.name for p in folder.iterdir()),expected=len(pack))

def whole(name,to,emit):
    """All files of a published pack as every launcher puts them down. Returns what the pack asks for."""
    import io,re,zipfile
    from concurrent.futures import ThreadPoolExecutor
    pack=next(p for p in json.loads((Path(__file__).resolve().parent.parent/'packs/packs.json').read_text()) if p['id']==name); to=to.resolve()
    def fetch(urls,sha1):
        for url in urls*2:
            assert url.startswith('https://')
            try:data=download(url)
            except OSError:time.sleep(2); continue
            if hashlib.sha1(data).hexdigest()==sha1:return data
        raise RuntimeError('download '+urls[0].rsplit('/',1)[1])
    def put(name,data):
        f=(to/name).resolve(); assert f.is_relative_to(to); f.parent.mkdir(parents=True,exist_ok=True); f.write_bytes(data)
    z=zipfile.ZipFile(io.BytesIO(fetch([pack['url']],pack['sha1']))); index=json.loads(z.read('modrinth.index.json'))
    rows=[f for f in index['files'] if (f.get('env') or {}).get('client')!='unsupported']
    with ThreadPoolExecutor(8) as pool:
        for f,data in pool.map(lambda f:(f,fetch(f['downloads'],f['hashes']['sha1'])),rows):put(f['path'],data)
    for part in('overrides/','client-overrides/'):
        for n in z.namelist():
            if n.startswith(part) and not n.endswith('/'):put(n[len(part):],z.read(n))
    options=to/'options.txt'; text=options.read_text(encoding='utf8',errors='replace') if options.exists() else ''
    options.write_text(re.sub('(?m)^(onboardAccessibility|pauseOnLostFocus|tutorialStep|fullscreen):.*\n?','',text).rstrip('\n')+'\nonboardAccessibility:false\npauseOnLostFocus:false\ntutorialStep:none\nfullscreen:false\n',encoding='utf8')
    emit('pack',id=pack['id'],version=pack['name'],mods=len(list((to/'mods').glob('*.jar'))),files=len(rows)); return pack

def some(name,folder,emit):
    """One of the sets of widely used mods, without the ones that don't start there."""
    from concurrent.futures import ThreadPoolExecutor
    sweep=Path(__file__).resolve().parent.parent/'sweep'; gone=json.loads((sweep/'gone.json').read_text())['gone'].get(name,[]); rows=[m for m in next(s for s in json.loads((sweep/(name.rsplit('-',1)[0]+'.json')).read_text()) if s['id']==name)['mods'] if m['file'] not in gone]
    def fetch(m):
        assert m['url'].startswith('https://'); data=download(m['url']); assert hashlib.sha1(data).hexdigest()==m['sha1'],m['file']; return m['file'],data
    folder.mkdir()
    with ThreadPoolExecutor(6) as pool:
        for file,data in pool.map(fetch,rows):(folder/file).write_bytes(data)
    emit('mods',verified=sorted(p.name for p in folder.iterdir()),expected=len(rows))

SHADER=('a9c8a6e6282baa102002a59a848430346ea81996','makeup')
def extras(folder,version,emit):
    """The resource pack and the shader pack that a player added."""
    import scene
    data=json.loads(download('https://api.modrinth.com/v2/version_file/'+SHADER[0]+'?algorithm=sha1')); body=download(next(f['url'] for f in data['files'] if f['hashes']['sha1']==SHADER[0])); assert hashlib.sha1(body).hexdigest()==SHADER[0]
    scene.files(folder,version,body); emit('extras',files=sorted(p.relative_to(folder).as_posix() for part in('resourcepacks','shaderpacks') for p in (folder/part).iterdir()))
