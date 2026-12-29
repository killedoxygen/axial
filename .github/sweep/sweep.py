"""One set of widely used mods: does it come up without the optimization, does its first start with it come up too, and can a new world be played? When only the optimized start fails, the mod is looked for."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import gzip, hashlib, io, json, os, re, shutil, subprocess as sp, sys, time, urllib.parse, urllib.request, uuid, zipfile
from time import sleep, monotonic
here=Path(__file__).resolve().parent; sys.path.insert(0,str(here.parent/'cross'))
import host, launcher, study
sys.path.insert(0,str(here)); import kept as states

name=sys.argv[1]; loader,version,_=name.rsplit('-',2)
number=int(version.split('.')[1]) if version.startswith('1.') else 99; chosen=dict(mods=[],asked=0) if name.endswith('-0') else next(s for s in json.loads((here/f'{"fabric" if loader=="quilt" else loader}-{version}.json').read_text()) if s['id']==name.replace('quilt','fabric',1)); told=json.loads((here/'gone.json').read_text()); gone=set(told['gone'].get(name.replace('quilt','fabric',1),[])+told['gone'].get(name,[])); chosen['mods']=[m for m in chosen['mods'] if m['file'] not in gone]; every={m['file']:m for m in chosen['mods']}
out=Path('results').resolve(); out.mkdir(exist_ok=True); lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'; root=lab/'game'; root.mkdir(parents=True); jars=lab/'jars'; jars.mkdir()
exe=Path('bin-new').resolve()/('axial-api'+('.exe' if host.win else '')); start=monotonic(); BUDGET=float(os.environ.get('BUDGET','7200'))
def emit(event,**details):
    row=json.dumps(dict(t=round(monotonic()-start,1),event=event,**details),ensure_ascii=False); print(row[:1500],flush=True)
    with (out/'sweep.jsonl').open('a',encoding='utf8') as f:f.write(row+'\n')
if host.win:
    # Windows writes down what Java was doing when Java itself broke.
    (out/'dumps').mkdir(exist_ok=True)
    for exe_ in('java.exe','javaw.exe'):
        for v in(['DumpFolder','REG_EXPAND_SZ',str(out/'dumps')],['DumpType','REG_DWORD','1'],['DumpCount','REG_DWORD','4']):sp.run(['reg','add','HKLM\\SOFTWARE\\Microsoft\\Windows\\Windows Error Reporting\\LocalDumps\\'+exe_,'/v',v[0],'/t',v[1],'/d',v[2],'/f'],capture_output=True)
def fetch(m):
    for n in range(4):
        try:
            data=urllib.request.urlopen(urllib.request.Request(m['url'],headers={'User-Agent':'Launcher-compatibility-check/1.0'}),timeout=120).read()
            if hashlib.sha1(data).hexdigest()==m['sha1']:(jars/m['file']).write_bytes(data); return data
        except OSError:sleep(3)
    raise RuntimeError('download '+m['file'])

# Which file a name in a report belongs to.
packages={}; configs={}; ids={}; mixes={}; plan=json.loads((here/'plan.json').read_text())
if name in plan.get('half',[]):
    # Two processors for the launcher and all that it starts stand for a slow computer.
    study.k.GetCurrentProcess.restype=study.w.HANDLE; study.k.SetProcessAffinityMask(study.w.HANDLE(study.k.GetCurrentProcess()),study.c.c_size_t(5))
def index(file,data,deep=0):
    z=zipfile.ZipFile(io.BytesIO(data))
    if not deep:mixes[file]=sum('mixin' in n.lower() for n in z.namelist())
    for n in z.namelist():
        if n.endswith('.class') and '/' in n and not n.startswith(('META-INF','org/spongepowered')):packages.setdefault(n.rsplit('/',1)[0].replace('/','.'),set()).add(file)
        elif n.endswith('.json') and '/' not in n and 'mixin' in n.lower():configs.setdefault(n,set()).add(file)
        elif n.endswith('.jar') and deep<2:
            try:index(file,z.read(n),deep+1)
            except zipfile.BadZipFile:pass
LIBRARIES=('connector-1','fabric-api','fabric-language-kotlin','mixinextras','architectury','cloth-config','kotlinforforge','yet_another_config')
def library(f):return any(l in f.lower() for l in LIBRARIES)
def owner(cls):
    pack=cls
    while '.' in pack:
        pack=pack.rsplit('.',1)[0]
        if pack in packages:return packages[pack]
    return set()
def suspects(text,files):
    """The mods that the first lines of a report name, in their order. The list of all mods further down says nothing."""
    text=re.split(r'(?m)^(?:-- System Details --|\s*Mod List:|\s*Fabric Mods:)',text)[0]; found=[]
    def add(some):
        some=[f for f in some if f in files and f not in found]
        if len(some)<4:found.extend(some)
    for l in text.splitlines()[:400]:
        for m in re.finditer(r"provided by '([\w-]+)'|(?:from|for) mod ([\w-]+)|\$([a-z][\w-]+)\$|([\w.-]+\.json)|((?:[a-z_][\w]*\.)+[\w$]+)",l):
            for i in m.group(1,2,3):
                if i in ids:add(ids[i])
            if m[4] in configs:add(configs[m[4]])
            if m[5] and not m[5].startswith(('net.minecraft.','java.','com.mojang.','net.fabricmc.loader','org.spongepowered.asm','net.minecraftforge.')):add(owner(m[5]))
    return [f for f in found if not library(f)]+[f for f in found if library(f)]
def dependants(f,files):return {g for g in files if f in every[g]['family']}
def refused(text,files):
    """The mods whose needs are not met, or one of two that exclude each other."""
    gone=set(); lines=text.splitlines()
    def by(i):return next((f for f in files if i in every[f]['ids']),None) or next((f for f in files if i in every[f]['inner']),None)
    for l in lines:
        m=re.search(r"[Mm]od '[^']*' \(([\w-]+)\) \S+ (requires|is incompatible with|conflicts with) (.*)",l)
        if m:
            a=by(m[1]); other=re.search(r"\(([\w-]+)\)",m[3]); b=by(other[1]) if other else None
            if m[2]!='requires' and b and (not a or len(dependants(b,files))<len(dependants(a,files))):a=b
            if a and not library(a):gone|=dependants(a,files)
            elif b and not library(b):gone|=dependants(b,files)
        m=re.search(r"The mod .* \(([\w-]+)\) requires mod|Failed to create mod instance\. ModID: ([\w-]+)",l)
        if m and by(m[1] or m[2]):gone|=dependants(by(m[1] or m[2]),files)
        m=re.search(r"Mod ID: '([\w-]+)', Requested by: '([\w-]+)'",l)
        if m and by(m[2]):gone|=dependants(by(m[2]),files)
    return gone

app=launcher.Launcher(exe,root,emit)
def text_of(log):
    try:return log.read_text(encoding='utf8',errors='replace')[-900000:]
    except OSError:return ''
# A line of a stack holds only names from the code, so it stays.
hide=re.compile(r'^(?!\s*at [^\s(]+\().*(?:JVM Flags|token|command(?!s\b)|java\.class\.path|session|--username|password)',re.I)
told_why={}
def settle(iid,mark,limit=1300):
    began=monotonic(); no=None; told=False; looked=0; work=root/'compiled/workspace/game'
    while monotonic()-began<limit:
        # Why a loader could not be prepared. The file goes away with the rest of the preparation.
        try:
            said=(root/'compiled/workspace/record.log').read_text(encoding='utf8',errors='replace')
            if said.strip() and said!=told_why.get('text'):told_why['text']=said; (out/f'refused-{len(list(out.glob("refused-*")))}.txt').write_text('\n'.join(l for l in said.splitlines() if not hide.search(l)),encoding='utf8')
        except OSError:pass
        # What a tool leaves when Java itself breaks, and what it does when it takes unusually long.
        for f in work.glob('hs_err*.log') if work.is_dir() else ():
            try:said=f.read_text(encoding='utf8',errors='replace')
            except OSError:continue
            if 'END.' in said[-400:] and not (out/f'preparation-{f.name}').exists():(out/f'preparation-{f.name}').write_text('\n'.join(l for l in said.splitlines() if not hide.search(l)),encoding='utf8'); emit('preparation_crash',rows=[l for l in said.splitlines() if l.startswith('#') and len(l)>3][:8])
        if monotonic()-began>200 and not told:
            told=True
            for pid in app.javas()[:2]:emit('slow_preparation',threads=host.stacks(pid,out/f'preparation-{pid}.stacks.txt'))
        # A preparation belongs to nobody who could answer a question.
        if monotonic()-began>30 and monotonic()-looked>20:
            looked=monotonic()
            for pid in app.javas()[:4]:host.asked(pid,out,'preparation',emit,True)
        for line in app.lines[mark:]:
            if 'Launch preparation settled' in line and iid in line:
                if 'prepared=true' in line:sleep(1); return True
                no=no or monotonic()
        if no and monotonic()-no>25 and not app.javas():return False
        if not no and monotonic()-began>240 and not app.javas() and not (root/'compiled/workspace').is_dir():return False
        sleep(.25)
    return False
def early(label,text):
    """Code of mods, or Mixin, on the thread that loads classes ahead. None of it belongs there."""
    text=re.sub(r'(thread="[^"]*">)\s*\d*\s*<log4j:Message><!\[CDATA\[',r'\1 ',text); rows=[l.strip()[:300] for l in text.splitlines() if re.search(r'\[Prepare startup classes/|thread="Prepare startup classes"',l) and not hide.search(l)]
    if rows:emit('early',label=label,lines=len(rows),rows=rows[:10])
REFUSED=r'Not beginning mod initialization phase|Incompatible mods found|Incompatible mod set|Missing or unsupported mandatory dependencies|broken mod state|Mod [Ll]oading has failed|Loading errors encountered|LoadingFailedException|ModLoadingException'
limit=[400]; age={}; commands={}; PLAIN='onboardAccessibility:false\npauseOnLostFocus:false\ntutorialStep:none\nrenderDistance:6\nsimulationDistance:5\nskipMultiplayerWarning:true\n'
def alone(label,game):
    """The same start without the launcher and without its entry point: whether a set really fails without Axial."""
    if label not in commands:return
    args=[x for x in commands[label] if not re.match(r'-XX:(?!HeapDumpPath)|-Dminecraft\.launcher|-Xbootclasspath/a:.*compiled|axial\.start\.Main$|-Dterminal\.jline',x)]
    if '--gameDir' not in args or any(re.search(r'axial\.(start|load|table)|^-javaagent|^-Xbootclasspath',x) for x in args):emit('alone',label=label,ended='not possible'); return
    # In a folder of its own, so that this is a first start too.
    here=lab/f'alone-{label}'; shutil.rmtree(here,ignore_errors=True); (here/'mods').mkdir(parents=True)
    for f in (game/'mods').glob('*.jar'):shutil.copyfile(f,here/'mods'/f.name)
    if number>12:(here/'options.txt').write_text(PLAIN)
    args[args.index('--gameDir')+1]=str(here); game=here; asked=0
    args[0]=args[0].removeprefix('\\\\?\\'); log=game/'logs/latest.log'; before=log.stat().st_mtime_ns if log.is_file() else 0; began=monotonic(); ended='crashed'; text=''; said=lab/f'alone-{label}.txt'; up=None
    with said.open('wb') as f:
        p=sp.Popen(args,cwd=game,stdout=f,stderr=sp.STDOUT,stdin=sp.DEVNULL,env={k:v for k,v in os.environ.items() if not k.startswith(('GITHUB_','ACTIONS_','RUNNER_'))})
        while p.poll() is None:
            sleep(.5)
            try:
                if log.stat().st_mtime_ns!=before:text=text_of(log)
            except OSError:pass
            if re.search(REFUSED,text):ended='refused'
            elif re.search('has successfully loaded [0-9]+ mods' if number<13 else 'Created: .*atlas',text):up=up or monotonic(); ended='came up' if monotonic()-up>15 else ended
            elif not up and monotonic()-max(began,asked)>45:asked=monotonic(); host.asked(p.pid,out,f'alone-{label}',emit)
            if ended=='crashed' and monotonic()-began>300:ended='hung'
            if ended!='crashed':sleep(3); p.kill(); break
        p.wait()
    spoken=[l.strip()[:300] for l in said.read_text(encoding='utf8',errors='replace').splitlines() if re.search('Exception|Error|Caused by',l) and not hide.search(l)]; emit('alone',label=label,ended=ended,after=round(monotonic()-began),rows=spoken[:5])
def play(iid,label,seconds=0):
    """One start through the launcher, to the title or for some time in the world."""
    commands.pop(label,None)
    game=root/'instances'/iid; log=game/'logs/latest.log'; before=log.stat().st_mtime_ns if log.is_file() else 0
    req=dict(instance_id=iid,intent_key=str(uuid.uuid4()),client_started_at_ms=int(time.time()*1000))
    if seconds:req.update(version_id=app.instance(iid)['version_id'],quick_play=dict(kind='world',name='trial'))
    since=time.time(); began=monotonic(); now=lambda:round(monotonic()-began,1); s=app.api('launch','POST',req); sid=s['session_id']; pid=None; text=''; size=-1; seen={}; ended=None; stopped=0; again=0; mark=len(app.lines)
    while not s['view_model']['terminal']:
        pid=pid or s.get('pid')
        if pid and label.startswith('plain') and label not in commands:
            try:commands[label]=study.keep(study.command(pid),lab/f'natives-alone-{label}')
            except Exception as e:commands[label]=[]
        try:
            st=log.stat()
            if st.st_mtime_ns!=before and st.st_size!=size:
                size=st.st_size; text=text_of(log); seen['grew']=now(); n=len(re.findall('Created: .*atlas',text))
                if n>seen.get('atlases',0):seen.update(atlases=n,last=now())
                if number<13 and re.search('has successfully loaded [0-9]+ mods',text):seen.setdefault('loaded',now())
                if ' joined the game' in text:seen.setdefault('joined',now())
                if re.search(REFUSED,text):seen.setdefault('refused',now())
        except OSError:pass
        if not ended and s['stop_allowed']:
            up=seen.get('loaded') and max(seen['loaded'],seen.get('last',0)) if number<13 else seen.get('last'); calm=up and now()>=min(max(up,seen['grew']),up+30)+12
            if seen.get('refused') and now()>seen['refused']+4:ended='refused'
            elif seconds and seen.get('joined') and now()>seen['joined']+seconds:ended='came up'
            elif not seconds and calm:ended='came up'
            elif not up and now()>20+max(seen.get('grew',0),seen.get('asked',0)):seen['asked']=now(); host.asked(pid,out,label,emit)
            elif now()>(420 if seconds else limit[0]):
                ended='hung'; emit('hang',label=label,after=now(),seen=seen,threads=host.stacks(pid,out/f'{label}.stacks.txt'))
            if ended:
                if ended=='came up':
                    # How much room Java has taken for its data about classes, in MB. Past a limit it collects.
                    try:
                        names,values=(l.split() for l in sp.run([states.java/('jstat'+states.end),'-gc',str(pid)],capture_output=True,text=True,timeout=20).stdout.splitlines()[:2]); emit('class_data',label=label,**{k:round(float(v)/1024) for k,v in zip(names,values) if k in('MC','MU')})
                    except Exception as e:emit('class_data',label=label,error=repr(e)[:160])
                if ended=='came up' and (number<20 or not label.startswith(('plain','again','third'))):
                    try:kept[iid]=dict(args=study.keep(study.command(pid),lab/f'natives-{label}'),atlases=max(1,seen.get('atlases',1)))
                    except Exception as e:emit('not_kept',error=str(e)[:200])
                if ended=='came up' and label in look:
                    # Mods also do things some time after the start, such as asking for news. So all starts are read at the same age.
                    while now()<age.get('kept',0) and s['session_id']==sid and not s['view_model']['terminal']:sleep(.5); s=app.session(sid,iid)
                    if s['session_id']!=sid:again+=1; sid=s['session_id']; pid=s.get('pid'); ended=None; continue
                    if s['view_model']['terminal']:ended=None; break
                    age.setdefault('kept',now())
                    try:emit('kept',label=label,**states.write(pid,lab/f'{label}.kept.gz',lab)); held[label]=lab/f'{label}.kept.gz'
                    except Exception as e:emit('kept',label=label,error=repr(e)[:400])
                    if label=='linked' or label in CHANGED:
                        late='later' if label=='linked' else label+'-later'
                        # What a mod downloads while it starts may only be late. What is still missing half a minute later is missing.
                        sleep(30)
                        try:emit('kept',label=late,**states.write(pid,lab/f'{late}.kept.gz',lab)); held[late]=lab/f'{late}.kept.gz'
                        except Exception as e:emit('kept',label=late,error=repr(e)[:400])
                try:host.shot(pid,out/f'{label}.png'); (out/f'{label}.screen.png').unlink(missing_ok=True)
                except Exception as e:emit('capture_error',message=str(e)[:160])
                stopped=now(); app.api('launch/'+sid+'/kill','POST')
        if now()>900:raise TimeoutError('session did not settle')
        sleep(.1); s=app.session(sid,iid)
        # The launcher may start a game once more by itself. The first one failed all the same.
        if s['session_id']!=sid or pid and s.get('pid') and s['pid']!=pid:again+=1; sid=s['session_id']; pid=s.get('pid')
    if not ended:again+=app.quiet(iid)
    if again or ended=='came up' and [f for f in game.glob('crash-reports/*.txt') if f.stat().st_mtime>since]:ended='crashed'
    ended=ended or 'crashed'; report={}
    for _ in range(40):
        try:report=app.api('launch/reports/'+sid); break
        except RuntimeError:sleep(.15)
    text=text_of(log) if ended!='came up' else text; how=next((x for x in report.get('stages',[]) if x['stage']=='runtime_selection'),{})
    said=text
    if ended=='crashed':
        reports=sorted([*game.glob('crash-reports/*.txt'),*game.glob('hs_err*.log')],key=lambda f:f.stat().st_mtime)
        if reports:said=reports[-1].read_text(encoding='utf8',errors='replace'); (out/f'{label}.crash.txt').write_text('\n'.join(l for l in said.splitlines() if not hide.search(l)),encoding='utf8')
        else:
            at=[m.start() for m in re.finditer(r'(?m)^.*(?:/ERROR\]|/FATAL\]|Exception)',text)]; said=text[at[0] if len(at)<40 else at[-40]:] if at else text[-20000:]
            # What Java itself says before the game has a log of its own.
            spoken=[l.get('text','')[:400] for l in report.get('logs',[]) if not l.get('text','').lstrip().startswith('<log4j') and not hide.search(l.get('text',''))][-400:]; (out/f'{label}.java.txt').write_text('\n'.join(spoken),encoding='utf8'); spoken=spoken[-60:]
            if any('Exception' in l or 'Error' in l for l in spoken):said='\n'.join(spoken)+'\n'+said; emit('java_said',label=label,lines=[l for l in spoken if re.search('Exception|Error|Caused',l)][:6])
    if ended=='hung':
        # The threads that matter, as if it were a report.
        blocks=re.split(r'\n(?=")',(out/f'{label}.stacks.txt').read_text(encoding='utf8')); said='\n'.join(b for b in blocks if re.match(r'"(Render thread|main|Server thread)"',b) or 'waiting to lock' in b or 'deadlock' in b)[:60000]
    (out/f'{label}.log.gz').write_bytes(gzip.compress('\n'.join(l[:500] for l in text_of(log).splitlines() if not hide.search(l)).encode('utf8')))
    rows=[l.strip()[:260] for l in said.splitlines() if (l.startswith('\tat ') if ended=='hung' else re.search('Exception|Error|Caused by|Description|Mixin apply|requires|incompatible|Requested by',l)) and not hide.search(l)]
    if ended!='came up' and label.startswith('plain') and not seconds and commands.get(label):alone(label,game)
    marks=re.findall(r'ORDERCHECK (.*)',text)
    if (game/'longwait.txt').is_file():emit('wait',label=label,marks=(game/'longwait.txt').read_text().split('\n')); (game/'longwait.txt').unlink()
    if (game/'longwait-stacks.txt').is_file():(game/'longwait-stacks.txt').replace(out/f'{label}.waits.txt')
    if os.environ.get('ONLY')=='order':
        emit('order',label=label,marks=marks,mods=[f.name for f in (game/'mods').iterdir()],own=(game/'ordercheck.txt').read_text().split('\n') if (game/'ordercheck.txt').is_file() else None)
        (game/'ordercheck.txt').unlink(missing_ok=True); f=game/'ordercheck-setup.txt'
        if f.is_file():shutil.copyfile(f,out/f'{label}.setup.txt'); f.unlink()
    if (s.get('exit_code') or 0)<-1 or 'A fatal error has been detected by the Java' in text:emit('java_crash',label=label,exit=s.get('exit_code'),dumps=[f.name for f in (out/'dumps').glob('*')])
    if ended=='came up' and 'Preparing crash report' in text:emit('false_crash',label=label)
    early(label,text)
    emit('play',label=label,ended=ended,linked=how.get('result')!='original',selection=[how.get('result'),how.get('fallback_reason')],seen=seen,exit=s.get('exit_code'),again=again,**({} if ended=='came up' else dict(rows=rows[:12])))
    return dict(ended=ended,linked=how.get('result')!='original',text=said,rows=rows,up=seen.get('last',0))

marker=None; CHANGED=('before','out','in','set','added','cache'); kept={}; count=0; world=[]; look={'plain0','again','third','linked',*CHANGED,*(f'{x}-{y}' for x in CHANGED for y in 'ab')}; held={}
def visit(iid,label,seconds=120):
    """Older versions cannot open a world by themselves. An observer on the class path of the same start does it."""
    os.environ.update(GAME=loader.replace('quilt','fabric')+'-'+version,MODE='before' if number<13 else 'scene',KINDS='run',ORDER='run'); (lab/'run').mkdir(exist_ok=True); (lab/'run/replay.json').write_text(json.dumps(kept[iid]),encoding='utf8')
    import play as observer
    if (lab/'play/look.jar').exists():observer.build=lambda:None
    observer.prepare(); game=root/'instances'/iid; shutil.rmtree(game/'crash-reports',ignore_errors=True)
    ok,_,lines=observer.play('run',label,os.environ['MODE'],dict(studied=world[0].result()),dict(steps=f'join studied;sleep {seconds};stop'),540); marks=[l for _,l in lines]; said='\n'.join(marks); reports=sorted(game.glob('crash-reports/*.txt')); ended='came up' if ok else 'no world'
    if not ok and (reports or not any('WATCH' in l and 'playing' in l for l in marks[-400:])):ended='crashed' if reports or any(re.search('Exception in thread|Reported exception|Game crashed',l) for l in marks) else ended
    if reports:said=reports[-1].read_text(encoding='utf8',errors='replace')
    if not ok:(out/f'{label}.crash.txt').write_text('\n'.join(l[:500] for l in said.splitlines()[-4000:] if not hide.search(l)),encoding='utf8')
    rows=[l.strip()[:260] for l in said.splitlines() if re.search('Exception|Error|Caused by|Description',l) and not hide.search(l)]
    linked=any('linked classes in use' in l for l in marks); early(label,'\n'.join(marks)); emit('play',label=label,ended=ended,linked=linked,**({} if ok else dict(rows=rows[:12]))); return dict(ended=ended,linked=linked,text=said,rows=rows)
def translations(game):
    at=game/'mods/.connector'; return {f.relative_to(at).as_posix():(f.stat().st_mtime_ns,hashlib.sha256(f.read_bytes()).hexdigest()) for f in at.rglob('*') if f.is_file()} if at.is_dir() else {}
def translated(game,label):
    """Classes that Connector translated only in part: the name of a button's method stayed as it was."""
    jars=sorted((game/'mods/.connector').glob('*.jar')); names=[]
    for f in jars:
        with zipfile.ZipFile(f) as z:names+=[f'{f.name.split("_mapped")[0]}!{n}' for n in z.namelist() if n.endswith('.class') and b'Button$OnPress;' in (d:=z.read(n)) and b'\x00\x07onPress' in d]
    if jars:emit('translated',label=label,jars=len(jars),untranslated=names)
def trial(files,linked,label,also_world=True,after=None):
    """A new instance as a player makes it: mods, no settings yet."""
    global count
    count+=1; iid=app.create(loader,version,auto_optimize=False,max_memory_mb=5120); app.install(iid,300); game=root/'instances'/iid; (game/'mods').mkdir(parents=True,exist_ok=True)
    try:
        for f in files:shutil.copyfile(jars/f,game/'mods'/f)
        # Only the prepared start gets the mod that waits. All others set themselves up behind it there, so what is missing then needs its setup first.
        if marker and (linked or os.environ.get('ONLY')=='order'):shutil.copyfile(marker,game/'mods'/marker.name)
        if number>12:(game/'options.txt').write_text(PLAIN)
        def ready(label=label):
            mark=len(app.lines); began=monotonic(); there=translations(game); app.api('launch/prepare/'+iid,'POST'); done=settle(iid,mark)
            # The game's own translations stay as they are, down to the date. Only a folder without any gets some.
            if there or translations(game):now=translations(game); emit('translations',label=label,before=len(there),after=len(now),changed=sorted(f for f in there.keys()|now.keys() if there.get(f)!=now.get(f))[:8] if there else [],waits=any('translates a mod first' in l for l in app.lines[mark:]))
            parts=sorted({m[1] for l in app.lines[mark:] for m in [re.search(r'part="?([^"]+)',l)] if m and 'keeps its own' in l})
            why=[re.sub(r'https?://\S+','(address)',l)[-420:] for l in app.lines[mark:] if re.search('launch::|WARN|ERROR',l) and not hide.search(l) and 'settled' not in l and 'keeps its own' not in l]
            emit('prepared',label=label,done=done,seconds=round(monotonic()-began),parts=parts,**({} if done else dict(why=why[-6:]))); return done
        if linked:
            if label=='before' and play(iid,'before-first')['ended']!='came up':return dict(ended='not prepared',linked=False,text='',rows=[])
            app.patch(iid,auto_optimize=True); done=ready()
            if not done:
                # As for a player: this start is a normal one, and the game is prepared again after it.
                first=play(iid,label+'-normal'); sleep(3)
                if first['ended']!='came up' or not ready():return dict(ended='not prepared',linked=False,text='',rows=[])
        r=play(iid,label)
        # Prepared, and yet the original start: the launcher went back to it by itself.
        if linked and r['ended']=='came up' and not r['linked']:r['ended']='not linked'
        translated(game,label)
        if r['ended']!='came up' or not also_world:return r
        if after:
            if linked:sleep(3); ready(); r=play(iid,label+'-again')
            return after(iid)
        if world and world[0].result():
            if number>19:shutil.copytree(world[0].result(),game/'saves/trial')
            if linked:sleep(3); ready()
            if number<20:
                # The settings of the first start are written now, so this is the start that the visit repeats.
                again=play(iid,label+'-again')
                if again['ended']!='came up' or iid not in kept:return dict(again,stage='second start',first=r['linked'])
                try:w=visit(iid,label+'-world')
                except Exception as e:emit('no_visit',error=repr(e)[:300]); w=dict(ended='no world',linked=False,text='',rows=[repr(e)[:200]])
            else:w=play(iid,label+'-world',60)
            if w['ended']=='came up' and w['linked'] and label!='before':frames(iid,'prepared')
            w['stage']='world'; w['first']=r['linked']; r=w
        if label=='linked' and linked and r['ended']=='came up' and name in plan.get('change',{}):
            try:changes(iid,game,files,ready)
            except Exception as e:emit('change',error=repr(e)[:400])
        return r
    finally:
        if os.environ.get('ONLY')=='caches':
            for x in('.cache/connector','mods/.connector'):
                if (game/x).is_dir():shutil.copytree(game/x,lab/'caches'/label/x)
        for f in (game/'mods').glob('*'):
            try:f.unlink()
            except OSError:pass
        try:app.api('instances/'+iid+'?keep_files=false','DELETE')
        except Exception as e:emit('left',error=str(e)[:200])

SETTINGS=dict(lithium=(('lithium.properties','canary.properties','radium.properties'),'mixin.ai=false'),modernfix=(('modernfix-mixins.properties',),'mixin.perf.faster_texture_stitching=false'),sodium=(('sodium-mixins.properties','embeddium-mixins.properties','rubidium-mixins.properties'),'mixin.features=false'))
def another(f):
    """The next older version of a mod for the same game, or nothing."""
    m=re.search(r'/data/(\w+)/versions/(\w+)/',every[f]['url'])
    if not m:return None
    q=urllib.parse.urlencode(dict(loaders=json.dumps([loader.replace('quilt','fabric')]),game_versions=json.dumps([version]))); rows=json.loads(urllib.request.urlopen(urllib.request.Request(f'https://api.modrinth.com/v2/project/{m[1]}/version?{q}',headers={'User-Agent':'Launcher-compatibility-check/1.0'}),timeout=60).read())
    rows.sort(key=lambda r:r['date_published'],reverse=True); at=next((n for n,r in enumerate(rows) if r['id']==m[2]),None)
    for r in rows[at+1:] if at is not None else []:
        x=next((x for x in r['files'] if x['primary']),r['files'][0])
        if x['filename']!=f and x['filename'].endswith('.jar'):fetch(dict(file=x['filename'],url=x['url'],sha1=x['hashes']['sha1'])); return x['filename']
def changes(iid,game,files,ready):
    """What players do with a set that is prepared: they take a mod out, put it back, and change a setting. Two ordinary starts in the same folder show what is right."""
    what=plan['change'][name]; mods=game/'mods'
    def step(label,act,about,prepare=False):
        if left()<1300:emit('change',step=label,skipped='no time',**about); return None
        sleep(3); app.patch(iid,auto_optimize=True); was=ready(label); act()
        if prepare and not ready(label):
            # A new mod that another one has to translate first: this start is an ordinary one, and the next is prepared.
            first=play(iid,label+'-normal'); sleep(3); about=dict(about,normal=first['ended'],normal_linked=first['linked'],then=ready(label))
        r=play(iid,label); sleep(3); app.patch(iid,auto_optimize=False); own=[]
        for x in 'ab':own.append(play(iid,f'{label}-{x}')['ended']); sleep(3)
        emit('change',step=label,prepared=was,ended=r['ended'],linked=r['linked'],ordinary=own,rows=r['rows'][:6] if r['ended']!='came up' else [],**about)
        if r['ended']=='came up' and own==['came up']*2:lacks(f'{label}-a',f'{label}-b',(label,f'{label}-later'))
        for x in(label,f'{label}-later',f'{label}-a',f'{label}-b'):
            if x in held:
                for f in lab.glob(held.pop(x).name.replace('.kept.gz','.*')):f.unlink()
        return own==['came up']*2
    if 'cache' in what:
        # Two starts in a row, and nothing in between.
        sleep(3); app.patch(iid,auto_optimize=True); was=ready('same'); same=[play(iid,f'same{n}') for n in(1,2)]; emit('change',step='same',prepared=was,ended=[r['ended'] for r in same],linked=[r['linked'] for r in same])
        step('cache',lambda:shutil.rmtree(mods/'.connector'),dict(folder='mods/.connector'))
    if 'added' in what:
        for m in what['added']:
            fetch(m); right=step('added',lambda:shutil.copyfile(jars/m['file'],mods/m['file']),dict(mod=m['file']),True); (mods/m['file']).unlink(missing_ok=True)
            if right is not False:break
    if 'setting' in what:
        some=[f for f in files if every[f]['asked'] and dependants(f,files)=={f} and (mixes.get(f) or number<16) and not library(f) and not re.match('lithium|canary|radium|modernfix|sodium|embeddium|rubidium',f.lower())]; some.sort(key=lambda f:-mixes[f]); emit('may_go',mods=[(f,mixes[f]) for f in some[:8]])
        for f in some[:3]:
            if step('out',lambda:(mods/f).unlink(),dict(mod=f,mixins=mixes[f])) is not False:break
            shutil.copyfile(jars/f,mods/f)
        try:back=another(f)
        except Exception as e:emit('no_other_version',mod=f,error=repr(e)[:200]); back=None
        for g in dict.fromkeys((back or f,f)):
            if step('in',lambda:shutil.copyfile(jars/g,mods/g),dict(mod=g,instead_of=f)) is not False:break
            (mods/g).unlink()
        there,line=SETTINGS[what['setting']]; at=next((game/'config'/x for x in there if (game/'config'/x).is_file()),None)
        if not at:emit('change',step='set',skipped='no such file',files=[x.name for x in (game/'config').glob('*.properties')][:30]); return
        def write():at.write_text(at.read_text(encoding='utf8').rstrip('\n')+'\n'+line+'\n',encoding='utf8')
        step('set',write,dict(file=at.name,line=line),True)
        emit('setting_read',rows=[l[:200] for x in('set','set-a') for l in gzip.open(out/f'{x}.log.gz','rt',encoding='utf8') if re.search(r'(?i)overrid|options available|mixin\.(ai|features|perf\.faster_tex)',l)][:12])

MEASURED=('1.16.5','1.18.2','1.19.2','1.20.1','1.21.1')
def observer_for(**starts):
    """The observer plays the same starts again. Each has its command from the launcher, without the world that it opens by itself."""
    os.environ.update(GAME=loader.replace('quilt','fabric')+'-'+version,MODE='speed',KINDS=' '.join(starts),ORDER='')
    for kind,iid in starts.items():
        a=kept[iid]['args']; a=[x for n,x in enumerate(a) if not x.startswith('--quickPlay') and not (n and a[n-1].startswith('--quickPlay'))]; (lab/kind).mkdir(exist_ok=True); (lab/kind/'replay.json').write_text(json.dumps(dict(kept[iid],args=a)),encoding='utf8')
    import play as observer
    if (lab/'play/look.jar').exists():observer.build=lambda:None
    observer.prepare(); return observer
def recorded(tag):
    """What a play says about the data about classes: how much there was, and how often Java collected because of it."""
    rows=[json.loads(l) for l in gzip.open(out/f'{tag}.rows.gz','rt',encoding='utf8')]; notes=[r for r in rows if 'phase' in r]; at={r['phase']:r['at'] for r in notes}; found=next(r for r in rows if r.get('rows')=='frames'); frames=[]; now=0
    for d,v in zip(found['at'],found['value']):now+=d; frames.append((now,v/1000))
    stops=[round(float(m[1])-at['first']/1000) for l in (out/f'{tag}.gc').read_text(errors='replace').splitlines() if (m:=re.match(r'\[([\d.]+)s\] Safepoint "CollectForMetadataAllocation"',l))] if (out/f'{tag}.gc').exists() else []
    part=lambda a,b:[v for s,v in frames if at[a]<s<=at[b]]
    return dict(class_data={r['phase']:[r['meta']>>10,r['held']>>10] for r in notes if r['phase'] in('title','first','travel','stand','capped')},before=sum(x<0 for x in stops),in_world=[x for x in stops if x>=0],
        **{f'{k}_{what}':round(f(part(*phases))) for k,phases in(('first',('first','travel')),('new_land',('travel','rest'))) for what,f in(('longest',lambda v:max(v,default=0)),('over_50',lambda v:sum(x-50 for x in v if x>50)))})
def frames(iid,label):
    """The first minute in the world and one over new land, with every frame."""
    if version not in MEASURED:return
    try:observer=observer_for(**{label:iid})
    except Exception as e:emit('frames',label=label,ok=False,error=repr(e)[:300]); return
    # One long frame can be chance, so a set that had one is played more often.
    for n in range(plan.get('plays',{}).get(name,1)):
        tag=label if not n else f'{label}-{n+1}'
        try:
            ok,d,_=observer.play(label,tag,'speed',dict(studied=world[0].result()),dict(y=observer.HEIGHT,speed=10.9,stacks=0,wait=3,first=60,travel=60,rest=0,stand=0,capped=0),600,env=dict(LP_NO_RAST='true'))
            shutil.rmtree(d/'saves/studied',ignore_errors=True); emit('frames',label=tag,ok=ok,**recorded(tag))
        except Exception as e:emit('frames',label=tag,ok=False,error=repr(e)[:300])
def stay(off,new):
    """Ten minutes in the world with the same starts: ordinary, prepared, and prepared with more room for the data about classes."""
    observer=observer_for(off=off,new=new); order=['new','new:meta','off']; ended=[]
    for n in range(int(os.environ.get('ROUNDS','1'))):
        for kind in order[n%3:]+order[:n%3]:
            if left()<840:break
            tag=f'{kind.replace(":","-")}.{n}'; extra=['-Xlog:gc+metaspace=trace:file=OUT.meta:uptime:filecount=0']+(['-XX:MetaspaceSize=512M'] if ':meta' in kind else [])
            ok,d,_=observer.play(kind.split(':')[0],tag,'speed',dict(studied=world[0].result()),dict(y=observer.HEIGHT,speed=10.9,stacks=0,wait=3,first=60,travel=60,rest=0,stand=480,capped=0),1150,env=dict(LP_NO_RAST='true'),extra=extra); ended.append(ok)
            shutil.rmtree(d/'saves/studied',ignore_errors=True)
            try:emit('stayed',tag=tag,ok=ok,memory=json.loads((out/f'{tag}.samples.json').read_text())[-3][5:8],**recorded(tag))
            except Exception as e:emit('stayed',tag=tag,ok=ok,error=repr(e)[:300])
    return dict(ended='came up' if ended and all(ended) else 'no world',linked=True,text='',rows=[])

def counted(off,new):
    """The same two instances in turn, to the title only. For what happens by chance: how often in ordinary starts, and how often in prepared ones?"""
    ended=[]
    for n in range(plan.get('starts',8)):
        for kind,iid in(('off',off),('new',new))[::1 if n%2 else -1]:
            if left()<500:break
            label=f'{kind}{n}'; look.add(label); r=play(iid,label); found={}
            if label in held:
                found={f'{k} {t}':n for k,row in states.read(held[label]).items() for t,n in row.items() if re.search(plan['words'],k+' '+t)}; held.pop(label)
            ended.append(r['ended']=='came up'); emit('counted',kind=kind,label=label,ended=r['ended'],linked=r['linked'],up=r['up'],found=found)
    return dict(ended='came up' if ended and all(ended) else 'not all came up',linked=True,text='',rows=[])
def each(files):
    """Every group of mods is only prepared, not started. Where that is refused, the same step runs again and says where it gave up."""
    from threading import Thread
    for n,group in enumerate(plan['groups'][name]):
        some=sorted(f for f in files if any(m['file']==f and m['slug'] in group for m in chosen['mods'])); iid=app.create(loader,version,auto_optimize=False,max_memory_mb=5120); app.install(iid,300); game=root/'instances'/iid; (game/'mods').mkdir(parents=True,exist_ok=True); kept_record=lab/f'record{n}'; done=[]
        for f in some:shutil.copyfile(jars/f,game/'mods'/f)
        def hold():
            # The launcher clears its folder at once. A second name keeps the file, also while it still grows.
            while not done:
                try:
                    if not kept_record.exists():os.link(root/'compiled/workspace/record',kept_record)
                except OSError:pass
                sleep(.03)
        watch=Thread(target=hold); watch.start(); mark=len(app.lines); app.patch(iid,auto_optimize=True); app.api('launch/prepare/'+iid,'POST'); fine=settle(iid,mark,600); done.append(1); watch.join()
        said=[l[-160:] for l in app.lines[mark:] if 'tool failed' in l or 'Linking ended' in l]; emit('each',group=group,files=some,prepared=fine,said=said[-3:])
        if not fine and kept_record.exists():
            java=Path(os.environ['JAVA_HOME_25_X64'] if 'JAVA_HOME_25_X64' in os.environ else os.environ['JAVA_HOME_21_X64'])/'bin'; jar=next(j for j in (root/'compiled').glob('*.jar') if 'axial/Compiler.class' in zipfile.ZipFile(j).namelist()); at=lab/'trace'; at.mkdir(exist_ok=True)
            made=sp.run([str(java/'javac'),'-d',str(at),'-cp',str(jar),str(Path(__file__).parent/'trace/Trace.java')],capture_output=True,text=True); r=sp.run([str(java/'java'),'-Xmx3g',f'-Daxial.java={8 if number<17 else 17}','-cp',os.pathsep.join([str(jar),str(at)]),'Trace','table',str(kept_record),str(lab/f'table{n}'),''],capture_output=True,text=True,errors='replace',timeout=600)
            (out/f'trace{n}.txt').write_text(made.stderr+r.stderr[-60000:]+'\n--- printed\n'+r.stdout[-6000:],encoding='utf8')
        kept_record.unlink(missing_ok=True); app.api('instances/'+iid+'?keep_files=false','DELETE')
    return dict(ended='came up',linked=True,text='',rows=[])
def saved(iid,label):
    """What is in the world after the game closed: which chunks were written after the word to stop, and whether the files are whole."""
    text=gzip.open(out/f'{label}.log.gz','rt',encoding='utf8',errors='replace').read(); events=re.findall(r'timestamp="(\d+)"[^\n]*\n[^\n]*WATCH stopping',text)
    if not events:return dict(error='no time')
    stop=int(events[-1])/1000; at=root/'instances'/iid/'saves/studied'; row=dict(late={},all={},broken=0)
    for f in at.rglob('*.mca'):
        d=f.parent.parent.name; b=f.read_bytes(); late=every_one=0
        for i in range(1024):
            where=int.from_bytes(b[i*4:i*4+3],'big'); long=b[i*4+3]
            if not where:continue
            every_one+=1; late+=int.from_bytes(b[4096+i*4:4100+i*4],'big')>=int(stop); size=int.from_bytes(b[where*4096:where*4096+4],'big')
            if where*4096+4+size>len(b) or not 0<size<=long*4096:row['broken']+=1
        for k,v in(('late',late),('all',every_one)):row[k][d]=row[k].get(d,0)+v
    age=lambda f:round(f.stat().st_mtime-stop,2) if f.exists() else None; row.update(level=age(at/'level.dat'),players=[age(f) for f in (at/'playerdata').glob('*.dat')]); return row
def visits(off,new):
    """An older version, ordinary and prepared in turn: into the world, half a minute there, and closed. What does it say at the end?"""
    ended=[]
    for n in range(plan.get('starts',6)):
        for kind,iid in(('off',off),('new',new))[::1 if n%2 else -1]:
            if left()<500:break
            r=visit(iid,f'{kind}.{n}',30); ended.append(r['ended']=='came up'); last=[l.strip()[:300] for l in gzip.open(out/f'{kind}.{n}.log.gz','rt',encoding='utf8',errors='replace').read().split('WATCH stopping')[-1].splitlines() if re.search('Exception|Error',l)]; emit('visited',kind=kind,n=n,ended=r['ended'],linked=r['linked'],closing=last[:12],saved=saved(iid,f'{kind}.{n}'))
    return dict(ended='came up' if ended and all(ended) else 'not all came up',linked=True,text='',rows=[])
def worlds(off,new):
    """The same two instances in turn, each time for a minute in a new world. For a game that ends itself: how often in ordinary starts, and how often in prepared ones?"""
    ended=[]
    for n in range(plan.get('starts',4)):
        for kind,iid in(('off',off),('new',new))[::1 if n%2 else -1]:
            if left()<500:break
            save=root/'instances'/iid/'saves/trial'; shutil.rmtree(save,ignore_errors=True); shutil.copytree(world[0].result(),save); sleep(3); r=play(iid,f'{kind}{n}-world',60); ended.append(r['ended']=='came up'); emit('opened',kind=kind,n=n,ended=r['ended'],linked=r['linked'])
    return dict(ended='came up' if ended and all(ended) else 'not all came up',linked=True,text='',rows=[])
def turns(off,new):
    """The same world opened by the ordinary and the prepared start in turn, its land made anew each time. In one more round Java writes down what it compiled and which classes it loaded."""
    # A mod that changes its settings in every start makes the launcher prepare again. It does that only while none of its own games runs, and it does not know of these.
    app.close()
    for _ in range(60):
        if not app.javas():break
        sleep(1)
    emit('quiet',left=app.javas())
    observer=observer_for(off=off,new=new); many=plan.get('plays',{}).get(name,3); ended=[]; ways=plan.get('ways',{}).get(name,['off','new']); opened=[]
    for n in range(many+1):
        # Each kind comes first, second and so on about equally often. The third kind is prepared too, but opens the world only when the ordinary start would do it. The fourth is prepared, without the entry point that holds the thorough compiler back.
        turn=ways[n%len(ways):]+ways[:n%len(ways)]
        for kind in turn if n//len(ways)%2==0 or len(ways)==2 else turn[::-1]:
            if left()<700:break
            tag=f'{kind}.{n}'+('.rec' if n==many else ''); extra=[f'-Xlog:{what}:file=OUT.{end}:uptime:filecount=0' for what,end in(('jit+compilation=debug','jit'),('class+load=info','load'))] if n==many else []; late=dict(notbefore=sorted(opened)[len(opened)//2]) if kind=='late' and opened else {}
            try:
                ok,d,_=observer.play('new' if kind in('late','free') else kind,tag,'speed',dict(studied=world[0].result()),dict(y=observer.HEIGHT,speed=10.9,stacks=0,wait=3,first=60,travel=60,rest=0,stand=0,capped=0,**late),600,env=dict(LP_NO_RAST='true'),extra=extra,variant=('free',) if kind=='free' else ())
                ended.append(ok); shutil.rmtree(d/'saves/studied',ignore_errors=True); emit('turn',tag=tag,ok=ok,**late,**recorded(tag))
                if kind=='off':opened.append(next(int(t.rsplit('@',1)[1]) for t in (m[1] for m in json.loads((out/'play.jsonl').read_text(encoding='utf8').splitlines()[-1])['marks']) if t.startswith('open ')))
                for end in('jit','load') if n==many else ():
                    f=out/f'{tag}.{end}'
                    with f.open('rb') as a,gzip.open(f'{f}.gz','wb') as b:shutil.copyfileobj(a,b)
                    f.unlink()
            except Exception as e:emit('turn',tag=tag,ok=False,error=repr(e)[:300])
    return dict(ended='came up' if ended and all(ended) else 'no world',linked=True,text='',rows=[])
def new_world():
    """The server of the same version makes the save. Its land goes away again, so that the game with the mods makes it."""
    get=lambda u:urllib.request.urlopen(u,timeout=120).read(); row=next(v for v in json.loads(get('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'))['versions'] if v['id']==version)
    folder=lab/'server'; folder.mkdir(); (folder/'server.jar').write_bytes(get(json.loads(get(row['url']))['downloads']['server']['url'])); (folder/'eula.txt').write_text('eula=true\n')
    (folder/'server.properties').write_text('online-mode=false\nserver-ip=127.0.0.1\nserver-port=25599\nmax-tick-time=-1\nview-distance=4\ngamemode=creative\nlevel-seed=22\n')
    java=Path(os.environ['JAVA_HOME_25_X64' if number>21 else 'JAVA_HOME_21_X64' if number>16 else 'JAVA_HOME_8_X64'])/'bin'/('java.exe' if host.win else 'java')
    p=sp.Popen([java,'-Xmx2G','-jar','server.jar','nogui'],cwd=folder,stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.STDOUT)
    for l in p.stdout:
        if b'Done (' in l:p.stdin.write(b'save-all flush\nstop\n'); p.stdin.flush()
    p.wait()
    for d in('region','entities','poi','DIM-1','DIM1','playerdata','stats','advancements'):shutil.rmtree(folder/'world'/d,ignore_errors=True)
    (folder/'world/session.lock').unlink(missing_ok=True); save=folder/'world/level.dat'
    if loader in('forge','neoforge') and save.exists():
        # Mods with dimensions of their own make these loaders ask before the world opens. The answer is kept in the save.
        d=gzip.decompress(save.read_bytes()); head=b'\x0a\x00\x04Data'; key=b'confirmedExperimentalSettings'; save.write_bytes(gzip.compress(d.replace(head,head+b'\x01\x00'+bytes([len(key)])+key+b'\x01',1)))
    return folder/'world' if save.exists() else None

def lacks(first=None,second='again',labels=('third','linked','later')):
    """What the first optimized start has not collected, or has collected twice."""
    first=held.get(first) if first else next((held[x] for x in held if x.startswith('plain')),None)
    if not first or second not in held or not any(l in held for l in labels):emit('lacks',error='a start was not read',labels=labels,read=sorted(held)); return
    a,b=states.read(first),states.read(held[second]); words=plan.get('words')
    if words:
        # Everything that the starts say about one thing.
        for label,path in held.items():(out/f'{label}.words.txt').write_text('\n'.join(sorted(f'{k}\t{t}\t{n}' for k,row in states.read(path).items() for t,n in row.items() if re.search(words,k+' '+t))),encoding='utf8')
    for label in labels:
        if label not in held:continue
        rows,noisy=states.compare(a,b,states.read(held[label])); (out/f'{label}.lacks.txt').write_text('\n'.join('\t'.join(map(str,r)) for r in rows),encoding='utf8')
        emit('lacks',label=label,missing=sum(r[0]=='missing' for r in rows),more=sum(r[0]=='more' for r in rows),fields=len({r[1] for r in rows if r[1][0]!='#'}),noisy=noisy,handlers=[r[2][:120] for r in rows if r[0]=='missing' and re.search('Event(Handler|Listener)',r[2])][:30],mods=sorted({r[1].rsplit('.',1)[0][:90] for r in rows if r[1][0]!='#' and not r[1].startswith(('net.minecraft.','com.mojang.','com.google.','org.apache.'))})[:40])
    for label in labels:
        if label not in held or label=='linked':continue
        try:
            rows,seen=states.without(first,held[second],held[label]); (out/f'{label}.has.txt').write_text('\n'.join('\t'.join(r) for r in rows),encoding='utf8'); emit('members',label=label,classes=seen,missing=len(rows),rows=[' '.join(r)[:160] for r in rows][:12])
            # Why a class could not be read, for all starts of this comparison.
            for k in(first,held[second],held[label]):
                why=[l.rstrip('\n') for l in gzip.open(f'{k}.has.gz','rt',encoding='utf8',errors='replace') if l.startswith('#why')]; (out/f'{Path(k).name}.why.txt').write_text('\n'.join(why),encoding='utf8'); emit('unreadable',label=label,start=Path(k).name,count=len(why),rows=[w[:400] for w in why][:4])
        except Exception as e:emit('members',label=label,error=repr(e)[:300])
def caches():
    """Two translations of the same mods in fresh folders, entry by entry."""
    def entries(data,at=''):
        try:z=zipfile.ZipFile(io.BytesIO(data))
        except zipfile.BadZipFile:return {at:hashlib.sha256(data).hexdigest()}
        found={}
        for i in z.infolist():
            d=z.read(i); found.update(entries(d,f'{at}!{i.filename}') if i.filename.endswith('.jar') else {f'{at}!{i.filename}':hashlib.sha256(d).hexdigest()})
        return found
    sides=sorted((lab/'caches').glob('*')) if (lab/'caches').is_dir() else []; emit('caches',sides=[x.name for x in sides])
    if len(sides)<2:return
    a,b=({f.relative_to(x).as_posix():f.read_bytes() for f in x.rglob('*') if f.is_file()} for x in sides[:2]); emit('caches',files=len(a),only_first=sorted(a.keys()-b.keys())[:20],only_second=sorted(b.keys()-a.keys())[:20],equal=sum(a[f]==b[f] for f in a.keys()&b.keys()))
    for f in sorted(a.keys()&b.keys()):
        if a[f]==b[f]:continue
        x,y=entries(a[f]),entries(b[f]); same=x.keys()&y.keys(); other=sorted(n for n in same if x[n]!=y[n]); order=dates=None
        if zipfile.is_zipfile(io.BytesIO(a[f])):
            i,j=(zipfile.ZipFile(io.BytesIO(d)).infolist() for d in(a[f],b[f])); order=[e.filename for e in i]==[e.filename for e in j]; dates={e.filename:e.date_time for e in i}=={e.filename:e.date_time for e in j}
        emit('caches',file=f,entries=len(x),only_first=sorted(x.keys()-y.keys())[:6],only_second=sorted(y.keys()-x.keys())[:6],other_content=other[:12],others=len(other),same_order=order,same_dates=dates,sizes=[len(a[f]),len(b[f])])
        for n in other[:3]:
            if '!' in n and n.count('!')==1:
                for side,d in zip('ab',(a[f],b[f])):(out/f"{re.sub(r'[^\\w.-]','_',f+n)[-120:]}.{side}").write_bytes(zipfile.ZipFile(io.BytesIO(d)).read(n[1:]))
def left():return BUDGET-(monotonic()-start)
def failed(r):return r['ended'] not in('came up','not prepared','not linked')
def closed(files,without):
    """The rest of a set when some are gone, with nothing that needs them."""
    gone=set().union(*(dependants(f,files) for f in without)) if without else set(); return [f for f in files if f not in gone]
result=dict(set=name,asked=chosen['asked'],files=len(every)); code=0
try:
    with ThreadPoolExecutor(6) as pool:got=list(pool.map(fetch,chosen['mods']))
    for m,data in zip(chosen['mods'],got):
        index(m['file'],data)
        for i in m['ids']:ids.setdefault(i,set()).add(m['file'])
    for m in chosen['mods']:
        for i in m['inner']:ids.setdefault(i,{m['file']})
    del got; emit('begin',set=name,threads=os.cpu_count(),files=len(every),freeMB=shutil.disk_usage(root).free>>20)
    app.open(); files=sorted(every)
    if os.environ.get('ONLY')=='order':import order; marker=order.jar(loader,lab)
    if os.environ.get('ONLY','').startswith('wait-'):import order; marker=order.wait(loader,lab,os.environ['ONLY'][5:],plan.get('hold',0))
    # First of all the game itself, so that the preparation of this machine doesn't count for the set.
    for n in range(12):
        look.add(f'plain{n}'); r=trial(files,False,f'plain{n}',False)
        if r['ended']=='came up':limit[0]=max(100,3*r['up'])+(130 if os.environ.get('ONLY','').startswith('wait-') else 0); break
        # Java itself broke in a library of the game. That says nothing about a mod, so the same start again.
        if 'Problematic frame' in r['text'] and n<4:emit('java_broke',rows=[l for l in r['text'].splitlines() if l.startswith('# C ') or l.startswith('j ')][:4]); continue
        away=refused(r['text'],files)
        if not away:
            some=suspects(r['text'],files); away=dependants(some[0],files) if some else set()
        emit('repair',round=n,away=sorted(away),rows=r['rows'][:6])
        if not away or n==11:result.update(plain=r['ended']); raise SystemExit
        files=[f for f in files if f not in away]
    result.update(plain='came up',repairs=n,used=len(files),taken_out=sorted(set(every)-set(files)))
    if os.environ.get('ONLY')=='caches':result['again']=trial(files,False,'again',False)['ended']; caches(); raise SystemExit
    # Some sets open no world by themselves, so only their start counts.
    if name not in told['noworld'] and os.environ.get('ONLY')!='count':
        world.append(ThreadPoolExecutor(1).submit(new_world))
        if not world[0].result():emit('no_world')
    if os.environ.get('ONLY')=='each':result['each']=each(files)['ended']; raise SystemExit
    # Two starts without the optimization show what differs by itself.
    if os.environ.get('ONLY')=='data':result['stayed']=trial(files,False,'off',True,lambda off:trial(files,True,'new',True,lambda new:stay(off,new)))['ended']; raise SystemExit
    if os.environ.get('ONLY')=='turns':result['turns']=trial(files,False,'off',True,lambda off:trial(files,True,'new',True,lambda new:turns(off,new)))['ended']; raise SystemExit
    if os.environ.get('ONLY')=='worlds':result['worlds']=trial(files,False,'off',True,lambda off:trial(files,True,'new',True,lambda new:worlds(off,new)))['ended']; raise SystemExit
    if os.environ.get('ONLY')=='visits':result['visits']=trial(files,False,'off',True,lambda off:trial(files,True,'new',True,lambda new:visits(off,new)))['ended']; raise SystemExit
    if os.environ.get('ONLY')=='count':result['counted']=trial(files,False,'off',True,lambda off:trial(files,True,'new',True,lambda new:counted(off,new)))['ended']; raise SystemExit
    if os.environ.get('ONLY')!='plain':
        for label in('again','third') if os.environ.get('ONLY','').startswith(('third','wait-')) else () if os.environ.get('ONLY')=='order' else ('again',):result[label]=trial(files,False,label,False)['ended']
    if os.environ.get('ONLY')=='plain':result['plain_world']=trial(files,False,'plain',True)['ended']; raise SystemExit
    if name in plan.get('both',[]) and version in MEASURED and world and world[0].result():trial(files,False,'ordinary',True,lambda iid:frames(iid,'ordinary'))
    r=trial(files,True,'linked',os.environ.get('ONLY') not in('third','order','wait-common','wait-client')); lacks(); result.update(linked=r['ended'],was_linked=r['linked'],stage=r.get('stage','title')); found=[]
    if plan.get('change',{}).get(name,{}).get('before'):b=trial(files,True,'before'); emit('change',step='before',ended=b['ended'],linked=b['linked'],stage=b.get('stage','title'),rows=b['rows'][:6]); lacks(None,'again',('before','before-later'))
    if failed(r) and r.get('stage')=='world':
        p=trial(files,False,'plain-world'); result['plain_world']=p['ended']
        if p['ended']!='came up':r=dict(r,ended='came up')
    tries=0; current=files
    while failed(r) and left()>900:
        # The mods that the report names, one after the other. A different failure means that this one is gone and there is another.
        same=re.sub(r'\d+|0x\w+','',' '.join(r['rows'][:2])); some=suspects(r['text'],current); emit('suspects',files=some[:8]); cleared=False
        for f in some[:4]:
            if left()<700:break
            tries+=1; rest=closed(current,[f]); r2=trial(rest,True,f'without{tries}')
            if not failed(r2) or re.sub(r'\d+|0x\w+','',' '.join(r2['rows'][:2]))!=same:
                found.append(dict(mod=f,version=every[f]['version'],rows=r['rows'][:4])); emit('found',**found[-1]); current=rest; r=r2; cleared=True; break
        if cleared:continue
        # Nothing named helps, so halve it.
        asked=[f for f in current if every[f]['asked']]
        while len(asked)>1 and left()>1100:
            for half in(asked[:len(asked)//2],asked[len(asked)//2:]):
                tries+=1; some=sorted(set().union(*(every[f]['family'] for f in half))&set(current)); h=trial(some,True,f'half{tries}'); emit('half',asked=half,ended=h['ended'])
                if failed(h):asked=half; break
            else:emit('only_together',asked=asked); break
        if len(asked)==1:
            found.append(dict(mod=asked[0],version=every[asked[0]]['version'],rows=r['rows'][:4])); emit('found',**found[-1]); current=closed(current,asked); r=trial(current,True,f'after{tries}')
        else:result['unclear']=asked; break
    result.update(found=found,rest=r['ended'],trials=count)
except SystemExit:pass
except Exception as e:
    import traceback
    emit('failure',error=str(e)[:400],where=[(Path(x.filename).name,x.lineno) for x in traceback.extract_tb(e.__traceback__)]); code=1
finally:
    app.close(); emit('result',minutes=round((monotonic()-start)/60),**result)
sys.exit(code)
