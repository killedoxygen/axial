"""Starts a prepared game again and again until its first window, and reads the dump of each start that dies."""
from pathlib import Path
import json, os, re, shutil, subprocess as sp, sys, threading, time, urllib.request, zipfile, winreg
out=Path('results').resolve(); lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'; dumps=lab/'dumps'; dumps.mkdir()
def emit(event,**d):
    row=json.dumps(dict(event=event,**d)); print(row[:1500],flush=True)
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
part=os.environ.get('PART','debug'); sys.path.insert(0,str(Path(__file__).parent))
import study
def without(main):
    a=list(args)
    if main:
        i=a.index('axial.start.Main'); del a[i]; c=a.index('-cp') if '-cp' in a else a.index('-classpath'); a[c+1]=a[c+1].rsplit(';',1)[0]
    return a
image=[a for a in args if not a.startswith('-XX:SharedArchiveFile')]
few=args[:1]+['-XX:ActiveProcessorCount=3']+args[1:]
kinds=dict(full=args,nostart=without(True),noimage=image,few=few) if part=='kinds' else dict(debug=args)
script='.echo AXIAL-DEAD;.lastevent;r;.symopt+0x40;.reload /f jvm.dll;kn 80;ub @rip L12;u @rip L8;dps @rsp L120;!address @rip;~*kn 50;lmf;q'
end=time.monotonic()+float(os.environ.get('MINUTES','30'))*60; n=0; dead=dict.fromkeys(kinds,0); ran=dict.fromkeys(kinds,0)
while time.monotonic()<end and sum(dead.values())<(12 if part=='kinds' else 5):
    for kind,command in kinds.items():
        turn=ran[kind]
        if turn%2:study.forget()
        if turn%4<2:shutil.rmtree(cwd,ignore_errors=True); shutil.copytree(lab/'two'/'fresh',cwd,dirs_exist_ok=True)
        n+=1; ran[kind]+=1; began=time.monotonic(); lines=[]; ready=threading.Event(); broke=threading.Event()
        if kind=='debug':command=[str(cdb),'-g','-G','-hd','-xd','av','-c',script]+command
        p=sp.Popen(command,cwd=cwd,stdout=sp.PIPE,stderr=sp.STDOUT,stdin=sp.DEVNULL,env=env)
        def follow():
            for raw in p.stdout:
                l=raw.decode('utf8','replace').rstrip(); lines.append(f'{int(1000*(time.monotonic()-began)):6} {l[:400]}')
                if 'AXIAL-DEAD' in l:broke.set()
                if re.search('Reloading ResourceManager',l):ready.set()
        t=threading.Thread(target=follow,daemon=True); t.start()
        while p.poll() is None and not ready.is_set() and time.monotonic()-began<60 and not broke.is_set():ready.wait(.1)
        if broke.is_set():
            try:p.wait(300)
            except sp.TimeoutExpired:pass
        code=p.poll(); took=round(time.monotonic()-began,2); p.kill(); p.wait(); t.join(5)
        gone=broke.is_set() or code is not None
        if gone:
            dead[kind]+=1; (out/f'dead-{kind}-{n}.out').write_text('\n'.join(lines[-6000:]),encoding='utf8')
            for f in Path(cwd).glob('hs_err*'):shutil.move(f,out/f.name)
        if gone or n%30<=1:emit('start',n=n,cold=turn%2,fresh=turn%4<2,kind=kind,code=code,seconds=took,ready=ready.is_set())
emit('end',ran=ran,dead=dead)
