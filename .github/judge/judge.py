"""Fetches the mods of the plan and has Axial's own judge look at each of them."""
import hashlib,json,subprocess as sp,urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
here=Path(__file__).resolve().parent; plan=json.loads((here/'plan.json').read_text()); out=Path('results'); out.mkdir(); work=Path('work'); work.mkdir()
def get(url):return urllib.request.urlopen(urllib.request.Request(url,headers={'User-Agent':'Launcher-compatibility-check/1.0'}),timeout=120).read()
libs=[]
for n in('asm','asm-tree','asm-analysis','asm-commons','asm-util'):
    f=work/f'{n}.jar'; f.write_bytes(get(f'https://repo1.maven.org/maven2/org/ow2/asm/{n}/9.9.1/{n}-9.9.1.jar')); libs.append(str(f))
source=work/'source/axial'; source.mkdir(parents=True)
for f in Path('axial/runtime').rglob('*.java'):
    if f.read_text().split('package ',1)[-1].startswith('axial;') and '/test/' not in f.as_posix():(source/f.name).write_bytes(f.read_bytes())
path=':'.join(libs); sp.run(['javac','-nowarn','-cp',path,'-d','work/classes','-sourcepath','work/source',str(here/'Judge.java')],check=True)
for version,mods in plan['mods'].items():
    d=work/version; d.mkdir()
    def one(m):
        try:data=get(m[1])
        except OSError as e:print(m[0],e); return
        if hashlib.sha1(data).hexdigest()==m[2]:(d/m[0].replace('/','_')).write_bytes(data)
    with ThreadPoolExecutor(8) as p:list(p.map(one,mods))
    text=sp.run(['java','-Xmx4G','-cp',path+':work/classes','axial.Judge',str(version=='1.16.5').lower(),str(d)],capture_output=True,text=True); (out/f'{version}.txt').write_text(text.stdout+text.stderr); print(version,len(mods)); print(text.stdout[:60000]); print(text.stderr[-2000:])
