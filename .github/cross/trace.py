"""Records prepared starts with the system's own profiler: where the processor is, in the game, in Java and in Windows."""
from pathlib import Path
import json, os, re, subprocess as sp, sys, threading, time, urllib.request, zipfile
import study
out=Path('results').resolve(); lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'
def emit(kind,**d):print(json.dumps(dict(event=kind,**d))[:900],flush=True)
value=json.loads((lab/'two'/'replay.json').read_text(encoding='utf8')); args=value['args']; args[0]=re.sub(r'^\\\\\?\\','',args[0])
kits=Path(r'C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit'); xperf=kits/'xperf.exe'
if not xperf.exists():
    setup=lab/'adksetup.exe'; setup.write_bytes(urllib.request.urlopen('https://go.microsoft.com/fwlink/?linkid=2289980',timeout=120).read())
    r=sp.run([setup,'/quiet','/norestart','/features','OptionId.WindowsPerformanceToolkit'],timeout=900); emit('adk',code=r.returncode)
emit('xperf',exists=xperf.exists())
home=Path(args[0]).parent.parent; release=re.search(r'JAVA_VERSION="(.*?)"',(home/'release').read_text())[1]; symbols=lab/'symbols'; symbols.mkdir(exist_ok=True)
try:
    data=urllib.request.urlopen(f'https://aka.ms/download-jdk/microsoft-jdk-debugsymbols-{release}-windows-x64.zip',timeout=180).read(); z=lab/'symbols.zip'; z.write_bytes(data)
    with zipfile.ZipFile(z) as f:
        for n in f.namelist():
            if n.endswith('.pdb') and Path(n).name.split('.')[0] in('jvm','java','zip','nio','jimage','net'):(symbols/Path(n).name).write_bytes(f.read(n)); emit('symbol',name=n)
except Exception as e:emit('symbols',error=str(e),release=release)
os.environ['_NT_SYMBOL_PATH']=f'{symbols};{home/"bin"};{home/"bin"/"server"};srv*{lab/"cache"}*https://msdl.microsoft.com/download/symbols'; os.environ['_NT_SYMCACHE_PATH']=str(lab/'symcache')
for n in range(4):study.run(f'warm{n}',args,value['atlases'],out,emit)
def record(tag,flags,stacks,actions,env=None):
    raw=lab/f'{tag}-raw.etl'; etl=lab/f'{tag}.etl'
    r=sp.run([xperf,'-on',flags,*(['-stackwalk',stacks] if stacks else []),'-BufferSize','1024','-MinBuffers','256','-MaxBuffers','1024','-f',raw],capture_output=True,text=True); emit('on',tag=tag,code=r.returncode,text=(r.stdout+r.stderr)[-400:])
    study.run(tag,args,value['atlases'],out,emit,env=env)
    r=sp.run([xperf,'-d',etl],capture_output=True,text=True); emit('off',code=r.returncode,text=(r.stdout+r.stderr)[-300:],size=etl.stat().st_size>>20 if etl.exists() else 0)
    for name,action in actions.items():
        t=time.monotonic(); target=out/f'{tag}-{name}.txt'
        r=sp.run([xperf,'-i',etl,'-symbols','-o',target,'-a',*action],capture_output=True,text=True,timeout=1500); emit('action',name=name,code=r.returncode,text=(r.stdout+r.stderr)[-300:],seconds=round(time.monotonic()-t),size=target.stat().st_size>>20 if target.exists() else 0)
def slim(name,keep):
    p=out/name
    if not p.exists():return
    with p.open(encoding='utf8',errors='replace') as f,(out/(name[:-4]+'-slim.txt')).open('w',encoding='utf8') as g:
        for l in f:
            if re.match(keep,l.lstrip()):g.write(l)
    p.unlink()
record('cpu','PROC_THREAD+LOADER+PROFILE+DPC+INTERRUPT',None,dict(dump=['dumper'],profile=['profile','-detail']))
slim('cpu-dump.txt',r'(SampledProfile|T-|P-|Thread)')
record('chip','PROC_THREAD+LOADER+PROFILE+DPC+INTERRUPT',None,dict(dump=['dumper']),env=dict(GALLIUM_NOOP='true'))
slim('chip-dump.txt',r'(SampledProfile|T-|P-|Thread)')
record('fault','PROC_THREAD+LOADER+ALL_FAULTS',None,dict(dump=['dumper']))
slim('fault-dump.txt',r'(PageFault|HardFault|TransitionFault|DemandZero|CopyOnWrite|GuardPage|AccessV|T-)')
