"""Starts a prepared game again and again until its first window, and reads the dump of each start that dies."""
from pathlib import Path
import json, os, re, shutil, subprocess as sp, sys, threading, time, urllib.request, zipfile, winreg
out=Path('results').resolve(); lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'; dumps=lab/'dumps'; dumps.mkdir()
def emit(kind,**d):
    row=json.dumps(dict(event=kind,**d)); print(row[:1500],flush=True)
    with (out/'crash.jsonl').open('a') as f:f.write(row+'\n')
replay=lab/'two'/'replay.json'
value=json.loads(replay.read_text(encoding='utf8')); args=value['args']; args[0]=re.sub(r'^\\\\\?\\','',args[0]); cwd=args[args.index('--gameDir')+1]
for exe in ('java.exe','javaw.exe'):
    with winreg.CreateKey(winreg.HKEY_LOCAL_MACHINE,rf'SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\{exe}') as key:
        winreg.SetValueEx(key,'DumpFolder',0,winreg.REG_EXPAND_SZ,str(dumps)); winreg.SetValueEx(key,'DumpType',0,winreg.REG_DWORD,2); winreg.SetValueEx(key,'DumpCount',0,winreg.REG_DWORD,50)
home=Path(args[0]).parent.parent; release=re.search(r'JAVA_VERSION="(.*?)"',(home/'release').read_text())[1]; symbols=lab/'symbols'; symbols.mkdir(exist_ok=True)
data=urllib.request.urlopen(f'https://aka.ms/download-jdk/microsoft-jdk-debugsymbols-{release}-windows-x64.zip',timeout=180).read(); z=lab/'symbols.zip'; z.write_bytes(data)
with zipfile.ZipFile(z) as f:
    for n in f.namelist():
        if n.endswith('.pdb'):(symbols/Path(n).name).write_bytes(f.read(n)); (symbols/Path(n).name.replace('.dll.pdb','.pdb')).write_bytes(f.read(n))
cdb=Path(r'C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe'); emit('cdb',exists=cdb.exists())
env=dict(os.environ,_NT_SYMBOL_PATH=f'{symbols};srv*{lab/"cache"}*https://msdl.microsoft.com/download/symbols')
def read(dump,n):
    if not cdb.exists():
        shutil.copy(dump,out/dump.name); return
    r=sp.run([cdb,'-z',dump,'-c','.symopt+0x40;.reload /f jvm.dll;.ecxr;r;kn 60;u @rip-30 L20;!analyze -v;~*kn 40;lmf;q'],capture_output=True,env=env,timeout=900); (out/f'dump{n}.txt').write_bytes(r.stdout[-3000000:])
    text=r.stdout.decode(errors='replace'); emit('dump',n=n,size=dump.stat().st_size>>20,stack=[l[:140] for l in text.splitlines() if '!' in l][:40]); dump.unlink()
end=time.monotonic()+float(os.environ.get('MINUTES','35'))*60; n=0; dead=0
while time.monotonic()<end and dead<4:
    n+=1; began=time.monotonic(); lines=[]; ready=threading.Event(); p=sp.Popen(args,cwd=cwd,stdout=sp.PIPE,stderr=sp.STDOUT,stdin=sp.DEVNULL)
    def follow():
        for raw in p.stdout:
            l=raw.decode('utf8','replace').rstrip(); lines.append(f'{int(1000*(time.monotonic()-began)):6} {l[:300]}')
            if re.search('Reloading ResourceManager',l):ready.set()
    t=threading.Thread(target=follow,daemon=True); t.start()
    while p.poll() is None and not ready.is_set() and time.monotonic()-began<60:ready.wait(.1)
    code=p.poll(); took=round(time.monotonic()-began,2); p.kill(); p.wait(); t.join(5)
    if code is not None or n%20==0:emit('start',n=n,code=code,seconds=took)
    if code is not None:
        dead+=1; (out/f'dead{n}.out').write_text('\n'.join(lines[-200:]),encoding='utf8')
        for f in Path(cwd).glob('hs_err*'):shutil.move(f,out/f.name)
        time.sleep(4)
        for f in sorted(dumps.glob('*.dmp')):read(f,n)
emit('end',starts=n,dead=dead)
