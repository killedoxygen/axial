"""Replays the exact start of a prepared game with one change at a time and records where its time goes."""
from pathlib import Path
import ctypes as c, hashlib, json, os, re, shutil, subprocess as sp, sys, threading, time, urllib.request
import host
if host.win:
    from ctypes import wintypes as w
    k=c.WinDLL('kernel32',use_last_error=True)

def command(pid):
    if not host.win:
        return [x.decode() for x in Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')[:-1]]
    text=sp.check_output(['powershell','-NoProfile','-Command',f'[Console]::OutputEncoding=[Text.Encoding]::UTF8;(Get-CimInstance Win32_Process -Filter "ProcessId={pid}").CommandLine']).decode('utf8').strip()
    n=c.c_int(); split=c.WinDLL('shell32').CommandLineToArgvW; split.restype=c.POINTER(w.LPWSTR); split.argtypes=[w.LPCWSTR,c.POINTER(c.c_int)]
    a=split(text,c.byref(n)); return [a[i] for i in range(n.value)]

def keep(args,to):
    """The launcher removes the native libraries of a start when it ends, so the replays get their own copy."""
    names={re.match(r'-D(?:java\.library\.path|org\.lwjgl\.librarypath|jna\.boot\.library\.path|jna\.tmpdir|io\.netty\.native\.workdir)=(.*)',a)[1] for a in args if re.match(r'-D(?:java\.library\.path|org\.lwjgl\.librarypath|jna\.boot\.library\.path|jna\.tmpdir|io\.netty\.native\.workdir)=',a)}
    for i,name in enumerate(sorted(n for n in names if Path(n).is_dir())):
        copy=to/f'natives{i}'; shutil.copytree(name,copy,dirs_exist_ok=True)
        args=[a.replace(name,str(copy)) for a in args]
    return args

class Usage:
    def __init__(self,p):
        self.p=p
        if host.win:
            k.OpenProcess.restype=w.HANDLE
            self.h=int(p._handle)
    def now(self):
        """User and kernel seconds of the game, busy seconds of the whole machine, bytes read."""
        if host.win:
            t=[w.FILETIME() for _ in range(4)]; k.GetProcessTimes(w.HANDLE(self.h),*map(c.byref,t))
            s=[w.FILETIME() for _ in range(3)]; k.GetSystemTimes(*map(c.byref,s))
            f=lambda x:(x.dwHighDateTime<<32|x.dwLowDateTime)/1e7
            io=(c.c_ulonglong*6)(); k.GetProcessIoCounters(w.HANDLE(self.h),io)
            return [round(x,3) for x in (f(t[3]),f(t[2]),f(s[1])+f(s[2])-f(s[0]))]+[io[3]>>20]
        try:
            v=Path(f'/proc/{self.p.pid}/stat').read_text().rsplit(')',1)[1].split()
            s=[int(x) for x in Path('/proc/stat').read_text().splitlines()[0].split()[1:9]]
            io=int(re.search(r'rchar: (\d+)',Path(f'/proc/{self.p.pid}/io').read_text())[1])
            return [int(v[11])/100,int(v[12])/100,(sum(s)-s[3]-s[4])/100,io>>20]
        except (OSError,ValueError):return None
    def threads(self):
        if host.win:return None
        r={}
        for t in Path(f'/proc/{self.p.pid}/task').glob('*'):
            try:v=(t/'stat').read_text()
            except OSError:continue
            name=re.sub(r'[-# ]?\d+$','',v[v.index('(')+1:v.rindex(')')]); f=v.rsplit(')',1)[1].split()
            r[name]=round(r.get(name,0)+(int(f[11])+int(f[12]))/100,2)
        return r

MARKS=dict(user='Setting user|--username|Loading Minecraft',backend='Backend library|LWJGL [Vv]ersion',reload='Reloading ResourceManager',sound='Sound engine started')
def run(tag,args,atlases,out,emit,jcmd=None,limit=90,after=None,env=None):
    cwd=args[args.index('--gameDir')+1]; began=time.monotonic(); lines=[]; seen={}; count=[0]; ready=threading.Event()
    p=sp.Popen(args,cwd=cwd,stdout=sp.PIPE,stderr=sp.STDOUT,stdin=sp.DEVNULL,env=dict(os.environ,**(env or {})))
    use=Usage(p); base=use.now()
    def read():
        for raw in p.stdout:
            n=int(1000*(time.monotonic()-began)); l=raw.decode('utf8','replace').rstrip(); lines.append((n,l))
            for key,r in MARKS.items():
                if key not in seen and re.search(r,l):seen[key]=n
            if re.search('Created: .*atlas',l):
                count[0]+=1; seen['last']=n
                if count[0]>=atlases:ready.set()
    t=threading.Thread(target=read,daemon=True); t.start(); series=[]
    while p.poll() is None and not ready.is_set() and time.monotonic()-began<limit:
        u=use.now()
        if u:series.append([int(1000*(time.monotonic()-began)),u,use.threads()])
        ready.wait(.1 if host.win else .2)
    u=use.now(); total=[round(a-b,2) for a,b in zip(u,base)] if u and base else None
    threads=use.threads(); extra={}
    if jcmd and p.poll() is None:
        for name in ('Thread.print','PerfCounter.print'):
            try:extra[name]=sp.run([jcmd,str(p.pid),name],capture_output=True,timeout=30).stdout.decode('utf8','replace')
            except Exception as e:extra[name]=str(e)
    if after and p.poll() is None:after(p.pid)
    code=p.poll(); p.kill(); p.wait(); t.join(5)
    if 'Thread.print' in extra:
        r={}
        for m in re.finditer(r'(?m)^"(.*?)".*?cpu=([\d.]+)ms',extra['Thread.print']):
            name=re.sub(r'[-# ]?\d+$','',m[1]); r[name]=round(r.get(name,0)+float(m[2])/1000,2)
        threads=dict(java=r,all=threads)
    (out/f'{tag}.out').write_text('\n'.join(f'{n:6} {l[:300]}' for n,l in lines if not re.search('token|session',l,re.I)),encoding='utf8')
    (out/f'{tag}.study.json').write_text(json.dumps(dict(tag=tag,seen=seen,atlases=count[0],cpu=total,exit=code,threads=threads,series=series,perf=extra.get('PerfCounter.print')),indent=0),encoding='utf8')
    emit('study',tag=tag,seen=seen,atlases=count[0],cpu=total,exit=code)

def defender(on):
    sp.run(['powershell','-NoProfile','-Command',f'Set-MpPreference -DisableRealtimeMonitoring ${"false" if on else "true"}; '+('Remove-MpPreference -ExclusionPath "C:\\","D:\\","C:\\*","D:\\*"' if on else 'Add-MpPreference -ExclusionPath "C:\\","D:\\"')],capture_output=True)
    return sp.run(['powershell','-NoProfile','-Command','Get-MpComputerStatus|Select-Object AMServiceEnabled,RealTimeProtectionEnabled,IsTamperProtected|ConvertTo-Json -Compress; (Get-MpPreference).ExclusionPath -join ";"'],capture_output=True).stdout.decode(errors='replace').strip()


def forget():
    """The next start reads everything from the disk, like after a restart of the computer."""
    if not host.win:return sp.run('sync; echo 3 | sudo tee /proc/sys/vm/drop_caches',shell=True,capture_output=True).returncode
    class Privilege(c.Structure):_fields_=[('n',w.DWORD),('low',w.DWORD),('high',w.LONG),('state',w.DWORD)]
    adv=c.WinDLL('advapi32'); token=w.HANDLE(); k.GetCurrentProcess.restype=w.HANDLE
    adv.OpenProcessToken(w.HANDLE(k.GetCurrentProcess()),0x28,c.byref(token)); one=Privilege(1,0,0,2)
    adv.LookupPrivilegeValueW(None,'SeProfileSingleProcessPrivilege',c.byref(one,4)); adv.AdjustTokenPrivileges(token,False,c.byref(one),0,None,None)
    states=[]
    for what in (2,3,4):
        value=c.c_int(what); states.append(c.WinDLL('ntdll').NtSetSystemInformation(80,c.byref(value),4))
    return states

MAINS=('axial.start.Main','net.minecraft.client.main.Main','net.fabricmc.loader.impl.launch.knot.KnotClient','cpw.mods.bootstraplauncher.BootstrapLauncher')
def world(java,folder,emit):
    """The server of the same version makes the test world."""
    get=lambda u:urllib.request.urlopen(u,timeout=60).read()
    row=next(v for v in json.loads(get('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'))['versions'] if v['id']=='1.20.1')
    jar=json.loads(get(row['url']))['downloads']['server']; data=get(jar['url']); assert hashlib.sha1(data).hexdigest()==jar['sha1']
    folder.mkdir(parents=True); (folder/'server.jar').write_bytes(data); (folder/'eula.txt').write_text('eula=true\n')
    (folder/'server.properties').write_text('level-seed=7\nonline-mode=false\nserver-ip=127.0.0.1\nmax-tick-time=-1\nview-distance=10\n')
    p=sp.Popen([java,'-Xmx2G','-jar','server.jar','nogui'],cwd=folder,stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.STDOUT)
    for l in p.stdout:
        if b'Done (' in l:p.stdin.write(b'stop\n'); p.stdin.flush()
    emit('world',exit=p.wait(),files=sum(1 for _ in (folder/'world').rglob('*')))
    return folder/'world'

def join(tag,args,source,out,emit):
    a=list(args); d=Path(a[a.index('--gameDir')+1]); saves=d/'saves/studied'; shutil.rmtree(saves,ignore_errors=True); shutil.copytree(source,saves); (saves/'session.lock').unlink(missing_ok=True)
    i=next(n for n,v in enumerate(a) if v in('-cp','-classpath')); jar=str(Path(__file__).resolve().with_name('look.jar'))
    parts=a[i+1].split(os.pathsep); own=a[next(n for n in range(i+2,len(a)) if a[n] in MAINS)]=='axial.start.Main'
    parts[len(parts)-own:len(parts)-own]=[jar]; a[i+1]=os.pathsep.join(parts)
    m=next(n for n in range(i+2,len(a)) if a[n] in MAINS[1:]); a[m:m]=['Look']
    a[1:1]=['-Dwatch='+Path(__file__).with_name('names.txt').read_text().strip()]; a+=['--quickPlaySingleplayer','studied']
    options=d/'options.txt'; old=options.read_text()
    options.write_text(re.sub('(?m)^(renderDistance|simulationDistance|enableVsync|maxFps):.*\n','',old).rstrip('\n')+'\nrenderDistance:6\nsimulationDistance:8\nenableVsync:false\nmaxFps:260\n')
    began=time.monotonic(); p=sp.Popen(a,cwd=d,stdout=sp.PIPE,stderr=sp.STDOUT,stdin=sp.DEVNULL); use=Usage(p); timer=threading.Timer(240,p.kill); timer.start(); rows=[]; lines=[]
    for raw in p.stdout:
        l=raw.decode('utf8','replace').rstrip(); lines.append(l)
        if 'WATCH' in l:rows.append([int(1000*(time.monotonic()-began)),l[l.index('WATCH')+6:],use.now()])
        if 'WATCH done' in l:break
    timer.cancel(); p.kill(); p.wait(); options.write_text(old); shutil.rmtree(saves,ignore_errors=True)
    (out/f'{tag}.out').write_text('\n'.join(l[:300] for l in lines if not re.search('token|session',l,re.I)),encoding='utf8')
    emit('join',tag=tag,rows=rows)

def main():
    out=Path('results').resolve(); start=time.monotonic(); lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'
    def emit(kind,**details):
        row=json.dumps(dict(t=round(time.monotonic()-start,3),event=kind,**details),ensure_ascii=False); print(row[:700],flush=True)
        with (out/'run.jsonl').open('a',encoding='utf8') as f:f.write(row+'\n')
    if host.win:
        emit('machine',cpu=sp.run(['powershell','-NoProfile','-Command','(Get-CimInstance Win32_Processor|Select-Object Name,NumberOfCores,NumberOfLogicalProcessors,MaxClockSpeed|ConvertTo-Json -Compress)'],capture_output=True).stdout.decode().strip(),
             defender=sp.run(['powershell','-NoProfile','-Command','Get-MpComputerStatus|Select-Object AMServiceEnabled,RealTimeProtectionEnabled|ConvertTo-Json -Compress; (Get-MpPreference).ExclusionPath -join ";"'],capture_output=True).stdout.decode(errors='replace').strip())
    else:emit('machine',cpu=sp.run('lscpu | grep -E "Model name|Core|Thread|MHz"',shell=True,capture_output=True).stdout.decode())
    kinds={}
    for kind in ('two',):
        value=json.loads((lab/kind/'replay.json').read_text(encoding='utf8')); value['args'][0]=re.sub(r'^\\\\\?\\','',value['args'][0]); kinds[kind]=value
    old=kinds['two']; kinds={'one':old,'two':dict(old,args=old['args'][:1]+['-Daxial.many=2000000000']+old['args'][1:])}
    def cores(mask):
        """The game inherits the processors that this process may use."""
        if host.win:k.GetCurrentProcess.restype=w.HANDLE; k.SetProcessAffinityMask(w.HANDLE(k.GetCurrentProcess()),c.c_size_t(mask or (1<<os.cpu_count())-1))
    large='+' in os.environ['GAME']; limit=300 if large else 90
    for n in range(-1,4 if large else 8):
        for kind,value in kinds.items():run(f'{kind}{n}',value['args'],value['atlases'],out,emit,limit=limit)
        if n<0:continue
        cores(5)
        for kind,value in kinds.items():run(f'half-{kind}{n}',value['args'],value['atlases'],out,emit,limit=limit)
        cores(None)
    if large:return
    tool=next((str(p) for p in (Path(os.environ.get('JAVA_HOME_21_X64','.'))/'bin').glob('jcmd*')),None)
    for n in range(4):
        for kind,value in kinds.items():run(f'cpu-{kind}{n}',value['args'],value['atlases'],out,emit,jcmd=tool)
    value=kinds['three']; args=value['args']
    run('classes',args[:1]+['-Xlog:class+load=info:file='+str(out/'classes.txt').replace('\\','/').replace('C:','').replace('D:','')+':uptime','-Xlog:cds=info,class+path=info:file='+str(out/'cds.txt').replace('\\','/').replace('C:','').replace('D:','')+':uptime']+args[1:],value['atlases'],out,emit)
    a=list(args); i=next(n for n,v in enumerate(a) if v in('-cp','-classpath')); parts=a[i+1].split(os.pathsep); parts.append(str(Path(__file__).resolve().with_name('stacks.jar'))); a[i+1]=os.pathsep.join(parts)
    if 'axial.start.Main' not in args:return
    m=a.index('axial.start.Main')+1; a[m:m]=['Stacks']
    for n in range(4):run(f'stacks{n}',a[:1]+['-Dstacks='+str(out/f'stacks{n}.txt')]+a[1:],value['atlases'],out,emit)

if __name__=='__main__':
    if sys.argv[1:]==['defender']:
        for _ in range(20):
            state=defender(True); print(state,flush=True)
            if '"RealTimeProtectionEnabled":true' in state:break
            time.sleep(6)
    else:main()
