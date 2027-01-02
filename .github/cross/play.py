"""Plays the exact start of each kind with an observer: one path through a world, or a look at everything that the game made of its files."""
from pathlib import Path
import ctypes as c, gzip, hashlib, json, os, re, shutil, subprocess as sp, sys, threading, time, zipfile
import host, names, study

here=Path(__file__).resolve().parent
game=os.environ['GAME']; version=game.split('-')[1]
lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'; work=lab/'play'; out=Path('results').resolve()
MAINS=study.MAINS+('cpw.mods.modlauncher.Launcher',)
began=time.monotonic()
def emit(event,**details):
    row=json.dumps(dict(t=round(time.monotonic()-began,3),event=event,**details),ensure_ascii=False); print(row[:900],flush=True)
    with (out/'play.jsonl').open('a',encoding='utf8') as f:f.write(row+'\n')

def memory(pid,handle):
    """Resident, highest resident and private memory in MB."""
    if host.win:
        class Counters(c.Structure):_fields_=[('cb',c.c_ulong),('faults',c.c_ulong)]+[(n,c.c_size_t) for n in('peak','now','a','b','x','y','page','peakpage','private')]
        m=Counters(); m.cb=c.sizeof(m); fn=c.WinDLL('psapi').GetProcessMemoryInfo; fn.argtypes=[c.c_void_p,c.c_void_p,c.c_ulong]
        return [m.now>>20,m.peak>>20,m.private>>20] if fn(handle,c.byref(m),m.cb) else None
    try:v=dict(re.findall(r'(VmRSS|VmHWM|RssAnon):\s+(\d+)',Path(f'/proc/{pid}/status').read_text()))
    except OSError:return None
    return [int(v[k])>>10 for k in('VmRSS','VmHWM','RssAnon')] if len(v)==3 else None

def regions(p):
    """The memory of the game by kind in MB, taken and resident: its own, programs, and files that are only mapped, which Windows can drop at any time."""
    class Info(c.Structure):_fields_=[('base',c.c_void_p),('start',c.c_void_p),('first',c.c_ulong),('part',c.c_ulong),('size',c.c_size_t),('state',c.c_ulong),('protect',c.c_ulong),('type',c.c_ulong),('pad',c.c_ulong)]
    k,ps=c.WinDLL('kernel32'),c.WinDLL('psapi'); handle=c.c_void_p(int(p._handle)); at=0; info=Info(); taken={}; there={}; files={}; largest=[]
    k.VirtualQueryEx.argtypes=[c.c_void_p,c.c_void_p,c.c_void_p,c.c_size_t]; k.VirtualQueryEx.restype=c.c_size_t; ps.QueryWorkingSetEx.argtypes=[c.c_void_p,c.c_void_p,c.c_ulong]; ps.GetMappedFileNameW.argtypes=[c.c_void_p,c.c_void_p,c.c_wchar_p,c.c_ulong]
    while k.VirtualQueryEx(handle,at,c.byref(info),c.sizeof(info)):
        if info.state==0x1000:
            kind={0x20000:'own',0x40000:'mapped',0x1000000:'programs'}.get(info.type,'?'); taken[kind]=taken.get(kind,0)+info.size; here_=0
            for low in range(0,info.size,1<<26):
                n=min(1<<26,info.size-low)>>12; pages=(c.c_size_t*(2*n))(); pages[::2]=range(at+low,at+low+(n<<12),4096)
                if ps.QueryWorkingSetEx(handle,pages,c.sizeof(pages)):here_+=sum(v&1 for v in pages[1::2])<<12
            there[kind]=there.get(kind,0)+here_
            if kind=='mapped':
                name=c.create_unicode_buffer(600); ps.GetMappedFileNameW(handle,at,name,600); f=files.setdefault(name.value.rsplit('\\',1)[-1] or 'no file',[0,0]); f[0]+=info.size; f[1]+=here_
            elif kind=='own':largest.append((info.size>>20,here_>>20))
        at+=info.size
    mb=lambda d:{n:v>>20 for n,v in d.items()}
    return dict(taken=mb(taken),resident=mb(there),files=sorted(([n,a>>20,b>>20] for n,(a,b) in files.items() if a>>20),key=lambda x:-x[1])[:12],largest=sorted(largest,reverse=True)[:12])

def build():
    """Compiles the observer for the oldest Java. It stands last on the class path and hides itself there before the game looks."""
    classes=work/'classes'; classes.mkdir(parents=True)
    sp.run([Path(os.environ['JAVA_HOME_21_X64'])/'bin'/('javac.exe' if host.win else 'javac'),'-nowarn','--release','8','-d',classes]+sorted((here/'look').glob('*.java')),check=True)
    if os.environ['MODE']!='before':names.write(game,(here/'look/classes.txt').read_text().split(),work/'names.txt')
    with zipfile.ZipFile(work/'look.jar','w') as z:
        for f in classes.rglob('*.class'):z.write(f,f.relative_to(classes).as_posix())
    if host.win:
        # How many processors each Java counts when it may use two, without and with the number told.
        cores(True); seen={}
        for name in ('8','11','17','21','25'):
            home=os.environ.get(f'JAVA_HOME_{name}_X64')
            if home:seen[name]=[sp.run([Path(home)/'bin/java.exe',*more,'-cp',work/'look.jar','look.Count'],capture_output=True).stdout.decode().strip() for more in([],['-XX:ActiveProcessorCount=2'])]
        cores(False); emit('processors',counted=seen)
def at(a):return next(n for n,v in enumerate(a) if v in('-cp','-classpath'))
def main(a):return next(n for n in range(at(a)+2,len(a)) if a[n] in MAINS)
def own(a):return a[main(a)]=='axial.start.Main'

DATA={'1.7.10':0,'1.8.9':0,'1.12.2':1343,'1.16.5':2586,'1.18.2':2975,'1.19.2':3120,'1.20.1':3465,'1.21.1':3955,'26.4.1':5141}
def options(folder,distance,**more):
    rows=dict(version=DATA[version],onboardAccessibility='false',renderDistance=distance,simulationDistance=8,pauseOnLostFocus='false',tutorialStep='none',enableVsync='false',maxFps=260,
        fullscreen='false',skipMultiplayerWarning='true',joinedFirstServer='true',autosaveIndicator='false'); rows.update(more)
    if DATA[version]<2000 and os.environ['MODE']=='speed':rows=dict(renderDistance=distance,maxFps=260,enableVsync='false',pauseOnLostFocus='false',fullscreen='false',**(dict(lang='en_us',version=1343,tutorialStep='none') if DATA[version] else dict(lang='en_US'))); rows.update(more)
    elif DATA[version]<2000:rows=dict(renderDistance=8,maxFps=30,clouds='false',particles=2,entityShadows='false',bobView='false',pauseOnLostFocus='false',enableVsync='false',fancyGraphics='true',lang='en_US' if version=='1.7.10' else 'en_us',**({} if version=='1.7.10' else dict(version=1343,tutorialStep='none')))
    # A preset would choose another distance at the first start.
    if DATA[version]>5000:rows['graphicsPreset']='"custom"'
    # The resource packs that a pack chose belong to its start.
    chosen=folder/'options.txt'; rows.update(re.findall('(?m)^(resourcePacks|incompatibleResourcePacks):(.*)$',chosen.read_text(encoding='utf8',errors='replace')) if chosen.exists() else [])
    chosen.write_text(''.join(f'{k}:{v}\n' for k,v in rows.items()),encoding='utf8')

def crashes(d,tag,args):
    """What Java writes when it breaks itself: its report without the command line and the environment, and the data to compile the same method again."""
    private=[args[n+1] for n,v in enumerate(args[:-1]) if v in('--accessToken','--clientId','--xuid') and len(args[n+1])>4]
    def text(file):
        # Windows holds the file until the broken game is really gone.
        for n in range(40):
            try:found=file.read_text(encoding='utf8',errors='replace'); file.unlink(); break
            except PermissionError:
                if n==39:found='held by another process'
                time.sleep(.5)
        for v in private:found=found.replace(v,'…')
        return found
    for n,file in enumerate(sorted(d.glob('hs_err*.log'))):
        rows=[]; skip=False
        for l in text(file).splitlines():
            # A section ends at the next line that starts like a heading.
            if re.match(r'(Environment Variables|VM Arguments|/proc/self/environ)',l):skip=True
            elif skip and re.match(r'(\[Global flags\]|Active Locale|Signal Handlers|Periodic native|-{5}|Logging|Release file|JNI global)',l):skip=False
            if not skip and not re.match(r'(Command Line|jvm_args|java_command|java_class_path|Host:|USERNAME|PATH)',l):rows.append(l[:600])
        (out/f'{tag}.crash{n}.txt').write_text('\n'.join(rows),encoding='utf8'); emit('crash',tag=tag,rows=[r for r in rows if r.startswith('#') and len(r)>3][:12])
    for n,file in enumerate(sorted(d.glob('replay_pid*.log'))):
        with gzip.open(out/f'{tag}.replay{n}.gz','wt',encoding='utf8') as f:f.write(text(file))

def held(f):
    """Windows can hold a file for a moment after the game is gone."""
    import hashlib
    for _ in range(20):
        try:return hashlib.blake2b(f.read_bytes(),digest_size=8).hexdigest()
        except OSError:time.sleep(.5)
    return 'held'

def command(a):
    """All that Java is told besides the class path, without the folders of this machine. Of long ones the start and a digest."""
    i=at(a); short=lambda x:re.sub(r'(?i)(D:|/home|C:)[^ ;:]*[/\\]','…/',x)
    return [x if len(x)<200 else x[:160]+' … '+hashlib.sha1(x.encode()).hexdigest()[:12] for x in map(short,a[1:i]+a[i+2:main(a)+own(a)+1])]+[f'{len(a[i+1].split(os.pathsep))} parts on the class path']

def play(kind,tag,mode,saves,plan,limit=900,distance=8,extra=(),env=None,settings={},variant=()):
    value=dict(kinds[kind]); a=list(value['args'])
    # Without the entry point that holds the thorough compiler back, or with a copy of it that stops at another level.
    if {'free','open','three','two','raise','once'}&set(variant):a.remove('axial.start.Main')
    # What goes with that entry point goes as well.
    if 'free' in variant:a=[x for x in a if x not in('-XX:SpecTrapLimitExtraEntries=0','-XX:+WhiteBoxAPI','-XX:-DisplayVMOutput')]
    if 'three' in variant:a[1:1]=['-Dlook.hold=3']
    # The thorough compiler works from the beginning, and all else that the entry point does stays.
    if 'open' in variant:a[1:1]=['-Dlook.hold=4']
    for how in {'two','raise','once'}&set(variant):a[1:1]=['-Dlook.hold=2','-Dlook.how='+how]
    # Objects get random numbers, so that lists that go by them come in another order each time.
    if any(x.startswith('mix') for x in variant):a[1:1]=['-XX:+UnlockExperimentalVMOptions','-XX:hashCode=0']
    # The prepared classes from their table, without the image of them.
    if 'imageless' in variant:a=[x for x in a if not x.startswith(('-XX:SharedArchiveFile=','-XX:ArchiveRelocationMode='))]
    if 'started' in variant:
        # An ordinary start behind the entry point of Axial, with the options that Axial gives it, and nothing else of Axial.
        given=kinds['main']['args']; end=next(n for n,x in enumerate(given) if x.startswith('--add-exports=') and x.endswith('=ALL-UNNAMED'))+1; mine=given[1:end]
        assert len(mine)==9 and mine[0].startswith('-Xbootclasspath/a:') and not any('axial.table' in x or 'Archive' in x for x in mine),mine
        a.insert(main(a),'axial.start.Main'); a[1:1]=mine
    if 'room' in variant:a[1:1]=['-XX:+UnlockExperimentalVMOptions','-XX:SpecTrapLimitExtraEntries=0']
    if 'auto' in variant:
        # A preset keeps a prepared start on Java 8. These are the options that such a game gets without one, as every older game does.
        a=[x for x in a if not x.startswith(('-XX:MaxGCPauseMillis=','-XX:G1NewSizePercent=','-XX:G1ReservePercent=','-XX:G1HeapRegionSize=','-XX:+DisableExplicitGC'))]
    if size:=next((x[3:] for x in variant if x.startswith('xms')),None):
        # The same start with another size of the heap to begin with.
        n=next(n for n,x in enumerate(a) if x.startswith('-Xms')); a[n]=f'-Xms{size}M'
    # Java cleans up its compiled code as often as it does by itself.
    if 'usual' in variant:a.remove('-XX:SweeperThreshold=70')
    if 'newer' in variant:
        # The original start on the Java that Axial would choose.
        other=kinds['new']['args']; a[0]=other[0]; value['java']=kinds['new']['java']; a[1:1]=[x for x in other if x.startswith('--add-opens')]
    # Newer Java counts the processors of the whole job on Windows, not the two that the game may use, and makes threads for four.
    if 'half' in variant:a[1:1]=['-XX:ActiveProcessorCount=2']
    if mode=='speed' and plan.get('samples'):a[1:1]=[f"-Dlook.samples={plan['samples']}"]
    d=Path(a[a.index('--gameDir')+1]); a[0]=re.sub(r'^\\\\\?\\','',a[0])
    for name,source in saves.items():
        shutil.rmtree(d/'saves'/name,ignore_errors=True)
        if source:shutil.copytree(source,d/'saves'/name); (d/'saves'/name/'session.lock').unlink(missing_ok=True)
    old=(d/'options.txt').read_bytes() if (d/'options.txt').exists() else None; options(d,distance,**settings)
    file=work/f'{tag}.properties'; go_file=work/f'{tag}.go'; rows=dict(plan,mode=mode,out=(out/tag).as_posix(),go=go_file.as_posix(),loaded=(work/'loaded.txt').as_posix(),names=(work/'names.txt').as_posix(),version=version)
    file.write_text(''.join(f'{k}={v}\n' for k,v in rows.items()),encoding='utf8')
    m=main(a)+own(a); entry=a[m].rsplit('.',1)[0]; a[m:m]=['look.Look',str(file)]; a[at(a)+1]+=os.pathsep+str(work/'look.jar')
    drive=lambda p:re.sub('^[A-Za-z]:','',Path(p).as_posix())
    a[1:1]=['-Xlog:gc,gc+init,safepoint:file='+drive(out/f'{tag}.gc')+':uptime:filecount=0'] if value['java']>8 else ['-Xloggc:'+str(out/f'{tag}.gc'),'-XX:+PrintGCDetails','-XX:+PrintGCTimeStamps','-XX:+PrintGCApplicationStoppedTime']
    # Forge for 1.17 and 1.18 starts in a module that only Java itself may enter.
    if not own(a) and '-p' in a and value['java']>8:a[1:1]=[f'--add-exports={entry}/{entry}=ALL-UNNAMED']
    a[1:1]=['-Daxial.diagnostics=true',*[x.replace('OUT',drive(out/tag)) for x in extra]]
    host_env=dict(os.environ,**(env or {})); lines=[]; marks=[]; samples=[]; started=time.monotonic(); now=lambda:int(1000*(time.monotonic()-started))
    cores('half' in variant); emit('told',tag=tag,entry='axial.start.Main' in a,options=[x for x in a if re.match('-XX:.*(SpecTrap|WhiteBox|DisplayVMOutput|ActiveProcessor|Unlock)',x)]+[x.split('=')[0] for x in a if 'Archive' in x],command=command(a))
    p=sp.Popen(a,cwd=d,stdin=sp.DEVNULL,stdout=sp.PIPE,stderr=sp.STDOUT,env={k:v for k,v in host_env.items() if v is not None}); cores(False); use=study.Usage(p)
    ahead=covered=turning=stuck=None
    if host.win:
        import front; ahead=front.Front(p,now); ahead.start()
    if host.win and plan.get('turns'):
        import turns; turning=turns.Turns(p,marks,out/f'{tag}.turns.gz'); turning.start()
    def sample():
        while p.poll() is None:
            u=use.now(); m=memory(p.pid,getattr(p,'_handle',None))
            if u and m:samples.append([now(),*u,*m]+([use.threads()] if not host.win and len(samples)%5==0 else []))
            time.sleep(1)
    threading.Thread(target=sample,daemon=True).start(); atlases=0; seen={}
    def late_end():
        emit('hang',tag=tag,after=limit,threads=host.stacks(p.pid,out/f'{tag}.stacks.txt')); p.kill()
    timer=threading.Timer(limit,late_end); timer.start()
    def go():
        if 'go' in seen:return
        seen['go']=now(); go_file.touch()
    late=threading.Timer(100,go); late.start()
    for raw in p.stdout:
        l=raw.decode('utf8','replace').rstrip(); lines.append((now(),l))
        if re.search('Created: .*atlas',l):
            atlases+=1; seen['last']=now()
            if atlases==value['atlases']:go()
        if 'WATCH ' in l:
            text=l[l.index('WATCH ')+6:].replace(']]></log4j:Message>',''); marks.append([now(),text])
            if text.startswith('done'):break
            if text.startswith('stopping'):seen['stopping']=now()
            # The step of 1.21.1 in which the client waits for the thread of its server to begin. It takes a tenth of a second.
            if plan.get('opens') and text.startswith('screen foa'):
                stuck=threading.Timer(0 if tag.endswith('.0') else 2,lambda:emit('stuck',tag=tag,dumps=[turns.dump(p.pid,out/f'{tag}.{i}.dmp',i) for i in range(3)],threads=host.stacks(p.pid,out/f'{tag}.stacks.txt'))); stuck.start()
            elif stuck and text.startswith('screen'):stuck.cancel()
            if text.startswith('title') and 'behind' in variant and covered is None:covered=front.cover()
            if text.startswith('rest') and mode=='speed' and host.win:
                try:emit('regions',tag=tag,**regions(p))
                except Exception as e:emit('regions',tag=tag,error=repr(e))
    if 'stopping' in seen:
        try:p.wait(90)
        except sp.TimeoutExpired:pass
    timer.cancel(); late.cancel(); code=p.poll(); p.kill(); p.wait()
    if ahead:
        ahead.join(5); emit('front',tag=tag,rows=ahead.rows[:60],left=front.end())
        if covered:covered.kill()
    if turning:
        turning.join(120)
        if turning.error or turning.is_alive():emit('turns',tag=tag,error=turning.error or 'still writing')
    crashes(d,tag,a)
    if (flight:=out/f'{tag}.flight.jfr').exists():
        # Every different stack once is a small part of it.
        read=sp.run([Path(os.environ['JAVA_HOME_21_X64'])/'bin'/('java.exe' if host.win else 'java'),here/'Frames.java',flight,out/f'{tag}.frames.gz'],capture_output=True); emit('frames',tag=tag,bytes=flight.stat().st_size,error=read.stderr.decode(errors='replace')[-600:]); flight.unlink()
    if (d/'options.txt').exists() and mode!='speed':shutil.copy(d/'options.txt',out/f'{tag}.options.txt')
    if old is not None:(d/'options.txt').write_bytes(old)
    hide=re.compile('token|session|password|secret',re.I)
    with gzip.open(out/f'{tag}.log.gz','wt',encoding='utf8') as f:f.write('\n'.join(f'{n:7} {l[:400]}' for n,l in lines if not hide.search(l)))
    (out/f'{tag}.samples.json').write_text(json.dumps(samples))
    ok=any(t.startswith('done') for _,t in marks) and not any(t.startswith(('failed','recorder failed','open failed')) for _,t in marks) or 'stopping' in seen and code==0
    emit('play',tag=tag,kind=kind,mode=mode,ok=ok,exit=code,loaded=seen.get('last'),linked=any('linked classes in use' in l for _,l in lines),marks=marks)
    return ok,d,lines

def bare(kind):
    """The start without the observer: where its classes come from and what the optimization says."""
    a=list(kinds[kind]['args']); d=Path(a[a.index('--gameDir')+1]); a[1:1]=['-Daxial.diagnostics=true','-verbose:class']; options(d,8); lines=[]; atlases=0; found={}
    p=sp.Popen(a,cwd=d,stdin=sp.DEVNULL,stdout=sp.PIPE,stderr=sp.STDOUT); timer=threading.Timer(240,p.kill); timer.start(); end=None
    for raw in p.stdout:
        l=raw.decode('utf8','replace').rstrip()
        m=re.search(r'\[class,load\s*\] (\S+) source: (.*)',l) or re.search(r'\[Loaded (\S+) from (.*)\]',l)
        if m:found[m[1]]=m[2]; continue
        lines.append(l); atlases+=bool(re.search('Created: .*atlas',l))
        if atlases==kinds[kind]['atlases'] and end is None:end=threading.Timer(8,p.kill); end.start()
    timer.cancel(); p.wait(); crashes(d,f'bare-{kind}',a); hide=re.compile('token|session|password|secret',re.I); game=re.compile(r'(net\.minecraft|com\.mojang\.(blaze3d|math|realmsclient))\.')
    if kind=='off':(work/'loaded.txt').write_text('\n'.join(sorted(n for n in found if game.match(n) and '$$' not in n and '/' not in n)))
    with gzip.open(out/f'bare-{kind}.log.gz','wt',encoding='utf8') as f:f.write('\n'.join(l[:400] for l in lines if not hide.search(l)))
    with gzip.open(out/f'bare-{kind}.classes.gz','wt',encoding='utf8') as f:f.write('\n'.join(f'{n}\t{"image" if "shared objects" in v else "made" if v.startswith(("__","jrt")) is False and "/" not in v else "file"}' for n,v in found.items()))
    emit('bare',kind=kind,atlases=atlases,classes=len(found),image=sum('shared objects' in v for v in found.values()),runtime=[l[l.index('Axial'):][:200] for l in lines if 'Axial' in l][:40])

def ruled(commands):
    """Newer games call their rules otherwise."""
    if not version.startswith('26'):return commands
    return [c.replace('doWeatherCycle','advance_weather').replace('doDaylightCycle','advance_time') for c in commands]
def world(folder,properties,commands,java,again=()):
    """The server of the same version makes the world. It can start once more with other commands."""
    row=next(v for v in json.loads(names.get('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'))['versions'] if v['id']==version)
    folder.mkdir(parents=True); (folder/'server.jar').write_bytes(names.get(json.loads(names.get(row['url']))['downloads']['server']['url'])); (folder/'eula.txt').write_text('eula=true\n')
    (folder/'server.properties').write_text('online-mode=false\nserver-ip=127.0.0.1\nmax-tick-time=-1\nview-distance=8\ngamemode=creative\nspawn-protection=0\n'+properties)
    for now in(commands,again) if again else (commands,):
        p=sp.Popen([java,'-Xmx3G','-jar','server.jar','nogui'],cwd=folder,stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.STDOUT); log=[]
        for l in p.stdout:
            log.append(l.decode('utf8','replace').rstrip())
            if b'Done (' in l:p.stdin.write(('\n'.join(ruled(now))+'\nstop\n').encode()); p.stdin.flush()
        emit('world',exit=p.wait(),files=sum(1 for _ in (folder/'world').rglob('*')),log=[l[:160] for l in log[-12:]])
    return folder/'world'

def reasons(tag,n):
    """Why the thorough compiler left methods of the land as calls of their own. The game was killed, so its compiler threads' own files are still there."""
    import tempfile,why
    files=sorted(Path(tempfile.gettempdir()).glob('hs_c*_pid*.log')); sizes=[f.stat().st_size for f in files]
    try:
        rows,texts,done=why.read(files,{'Mth.'+m for m in('lerp','lerp2','lerp3')}|{'ImprovedNoise.'+m for m in('gradDot','sampleAndLerp','noise')}|{'SimplexNoise.dot'})
        emit('why',tag=tag,files=sizes,rows=len(rows),stayed=len(texts),tasks=sum(done.values()))
        with gzip.open(out/f'{tag}.why.gz','wt',encoding='utf8') as f:f.write('\n'.join(map(json.dumps,rows)))
        with gzip.open(out/f'{tag}.tasks.gz','wt',encoding='utf8') as f:f.write('\n'.join(texts[:400]))
    except Exception as e:emit('why',tag=tag,files=sizes,error=repr(e))
    for i,f in enumerate(files):
        if n==0:
            with f.open('rb') as a,gzip.open(out/f'{tag}.{i}.raw.gz','wb') as b:shutil.copyfileobj(a,b)
        f.unlink(missing_ok=True)
    (out/f'{tag}.vm').unlink(missing_ok=True)

def compiled(tag,n):
    """What Java compiled in each part of a stay. Code of level 2 has no profile, so a method that stays in use goes from there to 3 and then to 4."""
    file=out/f'{tag}.jit'; row=re.compile(r'^\[([\d.]+)s\]\s*(\d+)\s+([%sbn! ]*)([1-4])\s+(\S+) (?:@ -?\d+ )?\((\d+) bytes\)(.*)$')
    marks=next(r['marks'] for r in map(json.loads,reversed((out/'play.jsonl').read_text(encoding='utf8').splitlines())) if r['event']=='play' and r['tag']==tag)
    when=lambda t:next((m[0]/1000 for m in marks if m[1].startswith(t)),None); trip=when('travel')
    if trip is None:file.unlink(); return
    parts=[('load',0),('title',when('title')),('join',when('open')),('first',when('playing'))]+[(f'trip {x}',trip+x) for x in range(0,60,5)]+[('stand',when('stand') or trip+60)]
    had={}; table={k:dict(n=[0]*5,size=[0]*5,again=0,againsize=0,fresh=0,thrown=0) for k,_ in parts}; hot={}
    for l in file.open(encoding='utf8',errors='replace'):
        m=row.match(l)
        if not m:continue
        t=float(m[1]); level=int(m[4]); name=m[5]+('%' if '%' in m[3] else ''); size=int(m[6]); part=table[[k for k,b in parts if b<=t][-1]]
        if 'made' in m[7]:part['thrown']+=1; continue
        old=had.setdefault(name,set()); part['n'][level]+=1; part['size'][level]+=size
        if level==3 and 2 in old and not old&{3,4}:part['again']+=1; part['againsize']+=size
        if level==4 and trip<=t<trip+40 and 4 not in old:hot[name]=[round(t-trip,1),size,''.join(map(str,sorted(old)))]
        old.add(level)
    emit('jit',tag=tag,parts=table); 
    with gzip.open(out/f'{tag}.hot.gz','wt',encoding='utf8') as f:f.write('\n'.join(f'{v[0]}\t{v[1]}\t{v[2]}\t{k}' for k,v in hot.items()))
    if n==1:
        with file.open('rb') as a,gzip.open(f'{file}.gz','wb') as b:shutil.copyfileobj(a,b)
    file.unlink()

HEIGHT={'1.8.9':'120','1.12.2':'120','1.16.5':'120'}.get(version,'150')
HEAVY=os.environ.get('WITHOUT','').startswith(('pack=','whole=','set='))
def small(MB):
    """From here on the games have the memory of a smaller computer."""
    if host.win:
        holder=sp.Popen([sys.executable,'-B',str(here/'hold.py'),MB],stdin=sp.PIPE,stdout=sp.PIPE); said=holder.stdout.readline().decode().strip(); emit('small',said=said); assert said.startswith('held'); time.sleep(60); return holder
    group='/sys/fs/cgroup/little'; sp.run(f'sudo mkdir -p {group}; echo {int(MB)<<20} | sudo tee {group}/memory.max; sync; echo 3 | sudo tee /proc/sys/vm/drop_caches; echo {os.getpid()} | sudo tee {group}/cgroup.procs',shell=True,check=True); emit('small',said=Path(group+'/memory.max').read_text())
AREA=['forceload add -256 -256 -1 -1','forceload add 0 -256 255 -1','forceload add -256 0 -1 255','forceload add 0 0 255 255','forceload remove all']
def primed(source,commands,java):
    """The game with its mods opens the world once, so no measured start has to convert anything."""
    ok,d,_=play('off','prime-'+source.parent.name,'prime',dict(source=source),dict(commands=';'.join(ruled(commands)),y=HEIGHT),900 if os.environ['MODE']=='scene' or HEAVY else 240)
    if not ok:raise SystemExit('The world has no start')
    to=work/('studied-'+source.parent.name); shutil.copytree(d/'saves/source',to); shutil.rmtree(d/'saves/source'); return to

def known(save,times,limit):
    """All the land along the flight is made beforehand, in a slow flight that sees further, so every play has the same land to load. The player is still at the start."""
    ok,d,_=play('off','known','speed',dict(studied=save),dict(times,speed=times['speed']/2,travel=2*times['travel']+60,stand=0),limit+times['travel']+60,distance=10)
    if not ok:raise SystemExit('The land was not made')
    to=work/'known'; shutil.copytree(d/'saves/studied',to); shutil.rmtree(d/'saves/studied'); shutil.copyfile(save/'level.dat',to/'level.dat'); shutil.rmtree(to/'playerdata',ignore_errors=True)
    if (save/'playerdata').exists():shutil.copytree(save/'playerdata',to/'playerdata')
    (out/'known.rows.gz').replace(out/'known.land.gz'); return to

def disturbed(tag):
    """Whether other programs on this machine took much of the play. Such a round is played once more."""
    s=json.loads((out/f'{tag}.samples.json').read_text()); others=[(x[0],x[3]-x[1]-x[2]) for x in s]
    return sum((q[0]-p[0])/1000 for p,q in zip(others,others[1:]) if q[1]-p[1]>.4*max(.001,(q[0]-p[0])/1000))>30

def covered(tag):
    """Whether another window was in front of the game for more than a second from the click on. Windows gives the game less of a processor then."""
    rows=[json.loads(l) for l in (out/'play.jsonl').read_text(encoding='utf8').splitlines()]; ahead=next((r['rows'] for r in rows if r['event']=='front' and r['tag']==tag),[]); marks=next(r['marks'] for r in rows if r['event']=='play' and r['tag']==tag)
    at=lambda w:next((m[0] for m in marks if m[1].startswith(w)),None); a,b=at('open'),at('done')
    return bool(a and b) and sum(max(0,min(q[0],b)-max(p[0],a)) for p,q in zip(ahead,ahead[1:]+[[b]]) if p[1]!='game')>1000

def moment():
    """When the prepared game has to open the world, in milliseconds after Play, so that its flight begins when the last ordinary one did."""
    plays=[r for r in map(json.loads,(out/'play.jsonl').read_text(encoding='utf8').splitlines()) if r['event']=='play' and r['mode']=='speed']
    def when(kind,what):
        for r in reversed(plays):
            if r['kind']==kind:
                for m in r['marks']:
                    if m[1].split()[0]==what:return m[0]
    flight,click=when('off','travel'),when('off','open'); opened,flown=when('main','open'),when('main','travel')
    at=flight-(flown-opened) if flown else click; emit('late',at=at,click=click,flight=flight); return int(at)

def speed(order,rounds,java,plan,old=False):
    global version
    if old:
        # A save of an older version, which every play opens for the first time.
        now,version=version,'1.15.2' if version=='1.16.5' else '1.16.5'
        try:save=world(work/'old','level-seed=7\n',['gamerule doWeatherCycle false','weather clear 1000000',*AREA,'save-all flush'],java)
        finally:version=now
        plan=dict(plan,first=60,travel=0,rest=0,stand=0,capped=0); rounds*=2
    elif DATA[version]<2000:
        # These servers cannot be told which land to make. They make it 192 blocks around the start of the world, when they start again. The rules hold from the beginning, so the game need not open the world before.
        save=world(work/'plain',f'level-seed={plan["seed"]}\ngamemode=1\n',['setworldspawn 0 100 0','gamerule doWeatherCycle false'],java,['gamerule spawnRadius 0','weather clear 1000000','time set 1000','save-all'])
    else:save=primed(world(work/'plain',f'level-seed={plan["seed"]}\n',['gamerule doWeatherCycle false','weather clear 1000000',*AREA,'save-all flush'],java),
        ['gamerule doWeatherCycle false','weather clear 1000000','gamemode creative @a','time set 1000','gamerule doDaylightCycle true'],java)
    times=dict(y=HEIGHT,speed=10.9,stacks=plan.get('stacks',0),states=plan.get('states',0),samples=plan.get('samples',0),turns=plan.get('turns',0),opens=plan.get('opens',0),busy=plan.get('busy',0),notbefore=int(1000*plan.get('notbefore',0)),reload=plan.get('reload',0),parks=plan.get('parks',0),**{k:plan[k] for k in('wait','first','travel','rest','stand','capped')}); limit=sum(plan[k] for k in('wait','first','travel','rest','stand','capped'))+(900 if HEAVY or os.environ.get('MEMORY_MB') else 240)+(1200 if plan.get('busy') else 0)
    if plan.get('known'):save=known(save,times,limit)
    holder=small(os.environ['MEMORY_MB']) if os.environ.get('MEMORY_MB') else None
    n=-1; again=0
    while (n:=n+1)<rounds:
        # Each kind comes first, second and so on equally often.
        turn=order[n%len(order):]+order[:n%len(order)]
        for i,kind in enumerate(turn if n//len(order)%2==0 else turn[::-1]):
            base=kind.split(':')[0]; env=dict(LP_NO_RAST=None if ':full' in kind else 'true',GALLIUM_NOOP='true' if ':noop' in kind else None)
            extra=(['-XX:+UnlockExperimentalVMOptions','-XX:+TrustFinalNonStaticFields'] if ':trust' in kind else [])+(['-XX:MetaspaceSize=256M'] if ':meta' in kind else [])+(['-XX:CompilerThreadPriority=0'] if ':fair' in kind else [])+(['-XX:+UnlockDiagnosticVMOptions','-XX:+LogCompilation','-XX:LogFile=OUT.vm'] if plan.get('why') else [])+(['-Xlog:jit+compilation=debug:file=OUT.jit:uptime:filecount=0'] if plan.get('jit') and (kinds[base]['java']>8 or 'newer' in kind) else []); tag=f'{kind.replace(":","-")}.{n}'
            play(base,tag,'speed',dict(studied=save),dict(times,notbefore=moment()) if ':late' in kind else dict(times,wait=50) if ':stay' in kind else dict(times,speed=5.6) if ':slow' in kind else times,limit,env=env,variant=kind.split(':')[1:],extra=extra,settings=dict(maxFps=60) if ':sixty' in kind else dict(maxFps=int(m[1])) if (m:=re.search(r':fps(\d+)',kind)) else {})
            if (out/f'{tag}.jit').exists():compiled(tag,n)
            # Read from the play itself, so that it holds without the recording too.
            told=[json.loads(l) for l in (out/'play.jsonl').read_text(encoding='utf8').splitlines()] if plan.get('opens') else []; seen=next((r['marks'] for r in reversed(told) if r['event']=='play'),[]); step=[m[0] for m in seen if m[1].startswith(('screen foa','screen fnr'))]
            if plan.get('opens') and len(step)>1 and step[1]-step[0]<1500:
                # Only a play that stood still keeps its files.
                for f in out.glob(f'{tag}.*'):
                    if n>1 and f.is_file():f.unlink()
            if plan.get('why'):reasons(tag,n)
            shutil.rmtree(Path(kinds[base]['args'][kinds[base]['args'].index('--gameDir')+1])/'saves/studied',ignore_errors=True)
            if time.monotonic()-began>plan.get('budget',18000):emit('budget'); return
        spoilt=[] if plan.get('opens') else [k for k in order if ':behind' not in k and (disturbed(f'{k.replace(":","-")}.{n}') or covered(f'{k.replace(":","-")}.{n}'))]
        # The recorder of the turns works beside the game itself and says whether others did.
        if spoilt and again<3 and not plan.get('turns'):again+=1; rounds+=1; emit('disturbed',round=n,plays=spoilt)

kinds={}
def prepare():
    for kind in os.environ['KINDS'].split():
        value=json.loads((lab/kind/'replay.json').read_text(encoding='utf8')); kinds[kind]=value; a=value['args']; a[0]=re.sub(r'^\\\\\?\\','',a[0])
        text=sp.run([a[0],'-version'],capture_output=True).stderr.decode(errors='replace'); m=re.search(r'version "(\d+)(?:\.(\d+))?',text); value['java']=int(m[2] if m[1]=='1' else m[1])
        i=at(a); flags=[re.sub(r'(?i)(D:|/home|C:)[^ ;:]*[/\\]','…/',x)[:200] for x in a[1:i]+a[i+2:main(a)]]
        emit('kind',kind=kind,java=text.splitlines()[:1],atlases=value['atlases'],main=a[main(a):main(a)+2][:1+own(a)],flags=flags,parts=len(a[i+1].split(os.pathsep)))
    if os.environ['MODE']!='start':build()

def cores(some):
    """The game inherits the processors that this process may use. Two of them stand for a slow computer."""
    if host.win:
        k=study.k; k.GetCurrentProcess.restype=study.w.HANDLE; k.SetProcessAffinityMask(study.w.HANDLE(k.GetCurrentProcess()),study.c.c_size_t(5 if some else (1<<os.cpu_count())-1))
    else:os.sched_setaffinity(0,{0,2} if some else range(os.cpu_count()))

def starts(order,rounds):
    """Only the start, up to the last texture atlas, with nothing added. The first round is not counted."""
    for n in range(-1,rounds):
        for some in(True,False):
            cores(some); turn=order[n%len(order):]+order[:n%len(order)]
            for kind in turn if n//len(order)%2==0 else turn[::-1]:
                value=kinds[kind.split(':')[0]]; a=value['args']
                if ':room' in kind:a=a[:1]+['-XX:+UnlockExperimentalVMOptions','-XX:SpecTrapLimitExtraEntries=0']+a[1:]
                if ':free' in kind:a=[x for x in a if x!='axial.start.Main']
                if ':log' in kind:
                    log=out/f'{n}.{2 if some else 4}.jit'; a=a[:1]+['-Xlog:jit+compilation=debug:file='+re.sub('^[A-Za-z]:','',log.as_posix())+':uptime:filecount=0']+a[1:]
                study.run(f'{kind.replace(":","-")}.{n}.{2 if some else 4}',a,value['atlases'],out,emit,limit=400)
                if ':log' in kind and log.exists():
                    # Methods and bytes that each level compiled, in every second.
                    found={}
                    for l in log.read_text(errors='replace').splitlines():
                        m=re.match(r'\[([\d.]+)s.*?\] +\d+ (.{5}) +(\d) +(.*?) \((\d+) bytes\)$',l)
                        if m:
                            row=found.setdefault(m[3],{}).setdefault(int(float(m[1])),[0,0]); row[0]+=1; row[1]+=int(m[5])
                    emit('levels',tag=f'{kind.replace(":","-")}.{n}.{2 if some else 4}',found=found,sample=log.read_text(errors='replace').splitlines()[1000:1004]); log.unlink()
            if time.monotonic()-began>plan.get('budget',18000):emit('budget'); return
    cores(False)

if __name__=='__main__':
    out.mkdir(exist_ok=True); plan=json.loads((here/'plan.json').read_text())
    # These worlds have land all along the path.
    plan['seed']={'1.16.5':7,'1.8.9':1222,'1.12.2':1222}.get(version,22)
    if host.win:cpu=sp.run(['powershell','-NoProfile','-Command','(Get-CimInstance Win32_Processor|Select-Object Name,NumberOfCores,NumberOfLogicalProcessors,MaxClockSpeed|ConvertTo-Json -Compress)'],capture_output=True).stdout.decode().strip()
    else:cpu=sp.run('lscpu | grep -E "Model name|Core|Thread|MHz"',shell=True,capture_output=True).stdout.decode()
    emit('machine',cpu=cpu,mode=os.environ['MODE']); prepare(); java=kinds['off']['args'][0]
    if os.environ['MODE']=='start':starts(os.environ['ORDER'].split(),plan['rounds'])
    elif os.environ['MODE'] in('speed','old'):speed(os.environ['ORDER'].split(),int(os.environ.get('ROUNDS') or plan['rounds']),java,plan,os.environ['MODE']=='old')
    else:
        import looks; looks.main(sys.modules['__main__'],java,plan)
