from pathlib import Path
import gzip
import io
import zipfile
from concurrent.futures import ThreadPoolExecutor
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

def whole(pack,folder,emit):
    """A complete pack as a game folder."""
    body=download(pack['url'])
    assert hashlib.sha1(body).hexdigest()==pack['sha1']
    archive=zipfile.ZipFile(io.BytesIO(body))
    files=json.loads(archive.read('modrinth.index.json'))['files']
    def target(name):
        path=(folder/name).resolve()
        assert path.is_relative_to(folder.resolve())
        path.parent.mkdir(parents=True,exist_ok=True)
        return path
    def one(item):
        if item.get('env',{}).get('client')=='unsupported':return
        url=item['downloads'][0]
        assert url.startswith('https://cdn.modrinth.com/')
        body=download(url)
        assert hashlib.sha512(body).hexdigest()==item['hashes']['sha512']
        target(item['path']).write_bytes(body)
    with ThreadPoolExecutor(4) as pool:list(pool.map(one,files))
    for side in('overrides/','client-overrides/'):
        for name in archive.namelist():
            if name.startswith(side) and not name.endswith('/'):target(name[len(side):]).write_bytes(archive.read(name))
    emit('mods',verified=sorted(p.name for p in (folder/'mods').iterdir()),expected=len(files))

def mods(case,folder,emit):
    pack=json.loads(Path(__file__).with_name('packs.json').read_text()).get(case,{})
    if not pack:return
    folder.mkdir()
    if 'url' in pack:return whole(pack,folder,emit)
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
