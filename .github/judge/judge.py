"""Fetches the mods of the plan and has Axial's own judge look at each of them."""
import hashlib,json,subprocess as sp,urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
here=Path(__file__).resolve().parent; plan=json.loads((here/'plan.json').read_text()); out=Path('results'); out.mkdir(); work=Path('work'); work.mkdir()
def get(url):return urllib.request.urlopen(urllib.request.Request(url,headers={'User-Agent':'Launcher-compatibility-check/1.0'}),timeout=120).read()
libs=[]
for n in('asm','asm-tree','asm-analysis','asm-commons','asm-util'):
    f=work/f'{n}.jar'; f.write_bytes(get(f'https://repo1.maven.org/maven2/org/ow2/asm/{n}/9.9.1/{n}-9.9.1.jar')); libs.append(str(f))
for f in Path('axial/runtime').rglob('*.java'):
    if '/test/' in f.as_posix() or '/start/' in f.as_posix():continue
    package=next((l[8:].strip(' ;') for l in f.read_text().splitlines() if l.startswith('package ')),''); d=work/'source'/package.replace('.','/'); d.mkdir(parents=True,exist_ok=True); (d/f.name).write_bytes(f.read_bytes())
for n in('Contents','Found','Threads'):
    d=work/'source/axial/runtime'; d.mkdir(parents=True,exist_ok=True); (d/f'{n}.java').write_text((work/f'source/axial/load/{n}.java').read_text().replace('package axial.load;','package axial.runtime;'))
for n,u in(('gson','https://repo1.maven.org/maven2/com/google/code/gson/gson/2.13.2/gson-2.13.2.jar'),('launchwrapper','https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar'),('modlauncher','https://maven.neoforged.net/releases/cpw/mods/modlauncher/10.0.9/modlauncher-10.0.9.jar')):
    f=work/f'{n}.jar'; f.write_bytes(get(u)); libs.append(str(f))
path=':'.join(libs); sp.run(['javac','-nowarn','-cp',path,'-d','work/classes','-sourcepath','work/source',str(here/'Judge.java')],check=True)
for version,mods in plan['mods'].items():
    d=work/version; d.mkdir()
    def one(m):
        try:data=get(m[1])
        except OSError as e:print(m[0],e); return
        if hashlib.sha1(data).hexdigest()==m[2]:(d/m[0].replace('/','_')).write_bytes(data)
    with ThreadPoolExecutor(8) as p:list(p.map(one,mods))
    text=sp.run(['java','-Xmx4G','-cp',path+':work/classes','axial.Judge',str(version=='1.16.5').lower(),str(d)],capture_output=True,text=True); (out/f'{version}.txt').write_text(text.stdout+text.stderr); print(version,len(mods)); print(text.stdout[:60000]); print(text.stderr[-2000:])
