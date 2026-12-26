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
                return response.read(100<<20)
        except OSError as err:
            if attempt==2 or getattr(err,'code',0)==404:raise
            time.sleep(3)

def mods(case,folder,emit):
    chosen=os.environ.get('WITHOUT','')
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

SHADER=('a9c8a6e6282baa102002a59a848430346ea81996','makeup')
def extras(folder,version,emit):
    """The resource pack and the shader pack that a player added."""
    import scene
    data=json.loads(download('https://api.modrinth.com/v2/version_file/'+SHADER[0]+'?algorithm=sha1')); body=download(next(f['url'] for f in data['files'] if f['hashes']['sha1']==SHADER[0])); assert hashlib.sha1(body).hexdigest()==SHADER[0]
    scene.files(folder,version,body); emit('extras',files=sorted(p.relative_to(folder).as_posix() for part in('resourcepacks','shaderpacks') for p in (folder/part).iterdir()))
