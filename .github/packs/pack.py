from pathlib import Path
import json, os, re, shutil, subprocess as sp, sys, threading, time, urllib.error, urllib.parse, urllib.request, uuid
from time import sleep, monotonic
import hashlib, io, zipfile
sys.path.insert(0,str(Path(__file__).resolve().parent.parent/'cross'))
import host, launcher, study

pack=next(p for p in json.loads(Path(__file__).with_name('packs.json').read_text()) if p['id']==sys.argv[1])
case=pack['loader']+'-'+pack['minecraft']; unicode_path=spaced=False
kind=os.environ['KIND']
out=Path('results').resolve()/kind
out.mkdir(exist_ok=True,parents=True)
root=Path(os.environ['RUNNER_TEMP']).resolve()/('Größe Spiele' if unicode_path else 'Game Files' if spaced else 'Lab')/kind/'game'
root.mkdir(parents=True)
exe=Path('bin-'+kind).resolve()/('axial-api'+('.exe' if host.win else ''))
start=monotonic()
def emit(kind,**details):
    row=json.dumps(dict(t=round(monotonic()-start,3),event=kind,**details),ensure_ascii=False)
    print(row[:2400 if kind=='stuck' else 550],flush=True)
    with (out/'run.jsonl').open('a',encoding='utf8') as f:f.write(row+'\n')

emit('begin',case=case,unicode=unicode_path,host=sys.platform,freeMB=shutil.disk_usage(root).free>>20)

loader,version=case.split('-')
source=dict(vanilla='vanilla',forge='net.minecraftforge',neoforge='net.neoforged',fabric='net.fabricmc.fabric-loader',quilt='org.quiltmc.quilt-loader')[loader]
def fetch(urls,sha1):
    error='wrong bytes'
    for url in urls*2:
        try:
            assert url.startswith('https://'); r=urllib.request.Request(url,headers={'User-Agent':'Launcher-compatibility-check/1.0'})
            data=urllib.request.urlopen(r,timeout=120).read()
            if hashlib.sha1(data).hexdigest()==sha1:return data
        except OSError as e:error=e; sleep(2)
    raise RuntimeError('download '+urls[0].rsplit('/',1)[1]+' '+str(error))
def unpack(to):
    """The files of the pack as every launcher puts them down."""
    from concurrent.futures import ThreadPoolExecutor
    z=zipfile.ZipFile(io.BytesIO(fetch([pack['url']],pack['sha1']))); index=json.loads(z.read('modrinth.index.json')); to=to.resolve()
    def put(name,data):
        f=(to/name).resolve(); assert f.is_relative_to(to); f.parent.mkdir(parents=True,exist_ok=True); f.write_bytes(data)
    rows=[f for f in index['files'] if (f.get('env') or {}).get('client')!='unsupported']
    with ThreadPoolExecutor(8) as pool:
        for f,data in pool.map(lambda f:(f,fetch(f['downloads'],f['hashes']['sha1'])),rows):put(f['path'],data)
    for part in('overrides/','client-overrides/'):
        for n in z.namelist():
            if n.startswith(part) and not n.endswith('/'):put(n[len(part):],z.read(n))
    emit('pack',id=pack['id'],version=pack['name'],mods=len(list((to/'mods').glob('*.jar'))),files=len(rows))
unpack(root.parent/'pack')
def javas():return app.javas()
def files():return sorted(p.relative_to(root/'compiled').as_posix() for p in (root/'compiled').rglob('*') if p.is_file() and 'workspace' not in p.parts)
app=launcher.Launcher(exe,root,emit); call=app.api; clean=launcher.clean
def current():return app.instance(iid)
def patch(**settings):app.patch(iid,**settings)

def create():
    global iid, game
    iid=app.create(loader,version,pack['build'],auto_optimize=True,max_memory_mb=6144)
    game=root/'instances'/iid
    game.mkdir(exist_ok=True,parents=True)
    shutil.copytree(root.parent/'pack',game,dirs_exist_ok=True)
    text=(game/'options.txt').read_text(encoding='utf8',errors='replace') if (game/'options.txt').exists() else ''
    text=re.sub('(?m)^(onboardAccessibility|pauseOnLostFocus|tutorialStep|fullscreen):.*\n?','',text)
    if version.split('.')[0]!='1' or int(version.split('.')[1])>12:(game/'options.txt').write_text(text.rstrip('\n')+'\nonboardAccessibility:false\npauseOnLostFocus:false\ntutorialStep:none\nfullscreen:false\n',encoding='utf8')
    app.install(iid,900)

def stacks(n):
    """What a preparation that does not end is doing."""
    for pid in javas():
        r=sp.run([str(Path(os.environ['JAVA_HOME_17_X64'])/'bin'/'jstack'),'-l',str(pid)],capture_output=True); (out/f'stack.{n}.{pid}.txt').write_bytes(r.stdout or r.stderr)
def settle(mark,limit=700):
    start=monotonic(); looked=0
    first_false=None
    while monotonic()-start<limit:
        for line in app.lines[mark:]:
            if 'Launch preparation settled' in line and iid in line:
                if 'prepared=true' in line:
                    sleep(2)
                    emit('settled',prepared=True,files=len(files()))
                    return True
                first_false=first_false or monotonic()
        if monotonic()-start>(looked+1)*220 and javas():looked+=1; stacks(looked)
        if first_false and monotonic()-first_false>25 and not javas():break
        if not first_false and monotonic()-start>300 and not javas() and not (root/'compiled/workspace').is_dir():break
        sleep(.25)
    said=[l for l in app.lines[mark:] if re.search('launch::|WARN|ERROR',l) and not re.search('capability|password|token|bearer',l,re.I)]
    emit('settled',prepared=False,files=len(files()),reason=[re.sub(r'https?://\S+','(address)',l)[-420:] for l in said if 'settled' not in l][-6:])
    return False

def assets(label):
    import hashlib
    for index in (root/'assets/indexes').glob('*.json'):
        data=json.loads(index.read_bytes())
        if not data.get('virtual'):continue
        tree=root/'assets/virtual'/index.stem
        missing=0
        counts={}
        for name,value in data['objects'].items():
            f=tree/name
            if not f.is_file() or hashlib.sha1(f.read_bytes()).hexdigest()!=value['hash']:
                missing+=1
            else:
                counts[f.suffix]=counts.get(f.suffix,0)+1
        emit('legacy_assets',label=label,index=index.name,checked=len(data['objects']),bad=missing,counts=counts)

def observe(pid,label):
    try:
        info=host.inspect(pid)
        emit('vm',label=label,**{k:v for k,v in info.items() if k!='executable'})
        if label=='first':
            java_path=Path(info.pop('executable'))
            probe=sp.run([java_path,'-version'],capture_output=True,timeout=10)
            emit('java_version',code=probe.returncode,output=probe.stderr.decode(errors='replace')[:400])
        if label=='second' and loader=='vanilla':
            tool=Path(os.environ['JAVA_HOME_21_X64'])/'bin'/('jcmd.exe' if host.win else 'jcmd')
            props=sp.run([tool,str(pid),'VM.system_properties'],capture_output=True,timeout=20).stdout.decode('latin1')
            global game_path
            game_path=re.search('(?m)^java.class.path=(.*)$',props)[1].strip().encode('latin1').decode('unicode_escape')
        if label=='zgc':
            tool=Path(os.environ['JAVA_HOME_21_X64'])/'bin'/('jcmd.exe' if host.win else 'jcmd')
            result=sp.run([tool,str(pid),'VM.flags'],capture_output=True,timeout=8)
            emit('jvm_flags',ok=result.returncode==0,zgc=b'+UseZGC' in result.stdout)
    except Exception as e:emit('inspection_error',error=str(e))

def shared():
    # Without arguments the game ends right after its entry point. The image must hold the classes up to there.
    java=next(p for p in (root/'runtime').rglob('java.exe' if host.win else 'java') if p.parent.name=='bin' and p.is_file() and 'gamma' in str(p))
    image=next((root/'compiled').glob('*.jsa'))
    ran=sp.run([java,'-XX:SharedArchiveFile='+str(image),'-Xlog:class+load','-cp',game_path,'net.minecraft.client.main.Main'],capture_output=True,timeout=60,cwd=out)
    lines=[l for l in ran.stdout.decode(errors='replace').splitlines() if 'source:' in l]
    emit('shared_classes',game=next((l.split('source:')[1].strip()[:40] for l in lines if 'client.main.Main ' in l),None),image=sum('shared objects file' in l for l in lines),archives=sum('source: file:' in l or 'source: jar:' in l for l in lines))

taken=[]
def asked(pid,label,after):
    """A window that another process of the game opened and that waits for the player: it is recorded and closed without an answer."""
    look=lambda s:sp.run(['powershell','-NoProfile','-NonInteractive','-Command','[Console]::OutputEncoding=[Text.Encoding]::UTF8;'+s],capture_output=True,timeout=60).stdout.decode('utf8','replace').strip()
    rows=json.loads(look(f'ConvertTo-Json -Compress @(Get-CimInstance Win32_Process -Filter "ParentProcessId={pid}" | ForEach-Object {{ $p=Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue; @{{pid=$_.ProcessId;name=$_.Name;title=$p.MainWindowTitle;window=[int64]$p.MainWindowHandle}} }})') or '[]')
    emit('asked',label=label,after=after,children=[dict(name=r['name'],title=r['title'],window=bool(r['window'])) for r in rows])
    for r in rows:
        if not r['window']:continue
        try:emit('capture',label=label,size=host.shot(r['pid'],out/f'{label}.asked{after//1000}.png'))
        except Exception as e:emit('capture_error',message=str(e)[:160])
        emit('closed',label=label,said=look(f"(Get-Process -Id {r['pid']}).CloseMainWindow()"))
def direct(label,folder,same=False,quick=False):
    """The same game without Axial: no launcher around it, with the settings of Java that the game's own launcher uses."""
    args=[x for x in taken if not re.match(r'-XX:(?!HeapDumpPath)|-Xm[sx]|-Dminecraft\.launcher|-Xbootclasspath/a:.*compiled|axial\.start\.Main$|-Dterminal\.jline',x)]; own=[x for x in args if re.search(r'axial\.(start|load|table)|^-javaagent|^-Xbootclasspath|SharedArchive',x)]
    if own:raise RuntimeError(f'{len(own)} parts of Axial in an ordinary start')
    if same:args=list(taken)
    # Java doesn't find its own files behind the long form of a path.
    args[0]=args[0].removeprefix('\\\\?\\')
    args[args.index('--gameDir')+1]=str(folder); args[1:1]=[] if same else '-Xmx6G -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M'.split()
    args[1:1]=[f'-XX:ErrorFile={out/(label+".hs_err.txt")}']; env={k:v for k,v in os.environ.items() if not k.startswith(('GITHUB_','ACTIONS_','RUNNER_'))}
    log=folder/'logs/latest.log'; before=log.stat().st_mtime_ns if log.is_file() else 0; began=monotonic(); now=lambda:int(1000*(monotonic()-began)); seen={}; size=-1; text=''; since=time.time()
    with (root.parent/f'{label}.said').open('wb') as said:
        p=sp.Popen(args,cwd=folder,stdout=said,stderr=sp.STDOUT,stdin=sp.DEVNULL,env=env); ended='crashed'
        while p.poll() is None:
            try:
                st=log.stat()
                if st.st_mtime_ns!=before and st.st_size!=size:
                    size=st.st_size; text=log.read_text(encoding='utf8',errors='replace')[-500000:]; seen['grew']=now(); n=len(re.findall(r'Created: .*atlas',text,re.I))
                    if n>seen.get('atlases',0):seen.update(atlases=n,last=now())
            except OSError:pass
            ready=seen.get('last') and min(max(seen['last'],seen['grew']),seen['last']+30000)
            if not ready and now()>25000+max(seen.get('grew',0),seen.get('asked',0)):seen['asked']=now(); asked(p.pid,label,now())
            if ready and (quick or now()>=ready+15000) or now()>300000:
                ended='came up' if ready else 'no title'
                if not ready:emit('hang',label=label,after=now(),seen=seen,threads=host.stacks(p.pid,out/(label+'.stacks.txt')))
                try:quick or host.shot(p.pid,out/(label+'.png'))
                except Exception as e:emit('capture_error',message=str(e)[:160])
                p.kill(); break
            sleep(.2)
        p.wait()
    for f in folder.glob('crash-reports/*.txt'):
        if f.stat().st_mtime>since:(out/(label+'.crash.txt')).write_text('\n'.join(l for l in f.read_text(encoding='utf8',errors='replace').splitlines() if not re.search('JVM Flags|token|command|java.class.path',l,re.I)),encoding='utf8')
    (out/(label+'.log')).write_text('\n'.join(l[:400] for l in text.splitlines() if not re.search('token|session|--username',l,re.I)),encoding='utf8')
    for f in out.glob(label+'.hs_err.txt'):f.write_text('\n'.join(l[:300] for l in f.read_text(encoding='utf8',errors='replace').splitlines() if not re.search('token|session|--|username|command',l,re.I)),encoding='utf8')
    if not text or ended=='crashed':
        rows=[l.strip()[:300] for l in (root.parent/f'{label}.said').read_text(encoding='utf8',errors='replace').splitlines() if not re.search('token|session|--|username',l,re.I)]; emit('said',label=label,lines=rows[-12:] if text else rows[:12])
    emit('direct',label=label,ended=ended,seen=seen,exit=p.returncode,options=sorted({re.split('[=:]',x)[0] if not x.startswith('-XX') else x[:40] for x in args[1:args.index('--gameDir')] if x.startswith('-')}),java=Path(args[0]).name); return ended
def play(label,world=False,change=False):
    emit('start',label=label)
    req=dict(instance_id=iid,intent_key=str(uuid.uuid4()),client_started_at_ms=int(time.time()*1000))
    if world:req.update(version_id=current()['version_id'],quick_play=dict(kind='world',name=label))
    log=game/'logs/latest.log'
    previous=log.stat().st_mtime_ns if log.is_file() else 0
    before=monotonic()
    def elapsed():return int(1000*(monotonic()-before))
    try:
        s=call('launch','POST',req)
    except RuntimeError as err:
        emit('refusal',label=label,message=str(err))
        return len(app.lines)
    sid=s['session_id']; session='launch/'+sid
    pid=None
    seen={}
    last_size=-1
    text=''
    mark=len(app.lines)
    stopped=arrived=False
    early=[]
    warnings_at=0
    while not s['view_model']['terminal']:
        if not pid and s.get('pid'):
            pid=s['pid']
            seen['spawn']=elapsed()
        if pid and len(early)<600 and elapsed()>=warnings_at and elapsed()<9000:
            try:early=[e['text'] for e in call(session+'/logs')['entries']]
            except RuntimeError:pass
            warnings_at=elapsed()+1000
        if s.get('boot_observed'):seen.setdefault('boot',elapsed())
        try:
            st=log.stat()
            if st.st_mtime_ns!=previous and st.st_size!=last_size:
                last_size=st.st_size
                text=log.read_text(encoding='utf8',errors='replace')[-500000:]
                n=elapsed()
                if re.search('has successfully loaded [0-9]+ mods',text):seen.setdefault('loaded',n)
                seen['grew']=n
                for key,pattern in [('reload','Reloading ResourceManager'),('sound','Sound engine started|OpenAL initialized'),('joined',' joined the game')]:
                    if re.search(pattern,text,re.I):seen.setdefault(key,n)
                count=len(re.findall(r'Created: .*atlas',text,re.I))
                if count>seen.get('atlases',0):seen.update(atlases=count,last=n)
        except OSError:pass
        ready=seen.get('joined') if world else seen.get('last')
        if version in('1.7.10','1.8.9','1.12.2'):ready=seen.get('loaded')
        if ready:ready=min(max(ready,seen.get('grew',0)),ready+30000)
        if os.environ.get('BOTH') and pid and not stopped and not ready and elapsed()>25000+max(seen.get('grew',0),seen.get('asked',0)):
            if not taken:taken.extend(study.keep(study.command(pid),root.parent/'taken'))
            seen['asked']=elapsed(); asked(pid,label,elapsed())
        if not stopped and s['stop_allowed'] and ((ready and elapsed()>=ready+15000) or elapsed()>(300000 if os.environ.get('BOTH') else 600000)):
            if pid and not ready:emit('hang',label=label,after=elapsed(),seen=seen,threads=host.stacks(pid,out/(label+'.stacks.txt')))
            if pid:
                observe(pid,label)
                try:emit('screenshot',label=label,size=host.shot(pid,out/(label+'.png')))
                except Exception as e:emit('capture_error',message=str(e)[:160])
            if pid and os.environ.get('BOTH') and not taken:taken.extend(study.keep(study.command(pid),root.parent/'taken'))
            if change:
                old=files()
                mod=root.parent/'verified/appleskin.jar'
                shutil.copyfile(mod,game/'mods'/mod.name)
                try:call('launch/prepare/'+iid,'POST')
                except Exception as e:emit('warm_request',result=str(e))
                sleep(3)
                emit('changed_live',old=old,during=files(),before_stop=app.session(sid)['process_alive'])
            mark=len(app.lines)
            emit('stop',label=label,elapsed=elapsed(),seen=seen)
            stopped=True; arrived=bool(ready)
            try:call(session+'/kill','POST')
            except (ConnectionError,urllib.error.URLError) as e:
                emit('stop_response_lost',error=str(e))
        if elapsed()>720000:raise TimeoutError('session did not settle')
        sleep(.05 if not stopped else .2)
        s=app.session(sid)
    for _ in range(40):
        try:
            report=call('launch/reports/'+s['session_id'])
            break
        except RuntimeError:sleep(.15)
    else:report={}
    # The API redacts launch logs. Preserve its stages and selected diagnostics only.
    diagnostic=re.compile('exception|fatal|error|warn|caused by|shared |archive|sharing|CDS|OpenGL|LWJGL|atlas|OpenAL|sound engine|joined the game|could not|failed|unsupported|missing|loading [0-9]+ mods|renderer|llvmpipe|JVM|Azul|java version|starting integrated',re.I)
    sensitive=re.compile('jvm flags|token|auth|secret|password|bearer|sessionid|https?://|username|--|uuid|xuid|access.key|arguments|command line',re.I)
    def selected(lines):return [clean(l) for l in lines if diagnostic.search(l) and not sensitive.search(l)][:350]
    report['logs']=selected(l['text'] for l in report.get('logs',[]))
    report['early']=selected(early)
    report['game']=selected(text.splitlines())
    (out/(label+'.json')).write_text(json.dumps(report,indent=2),encoding='utf8')
    stages={x['stage']:[x['result'],x['duration_ms'],x['fallback_reason']] for x in report.get('stages',[])}
    emit('play',label=label,seen=seen,selection=stages.get('runtime_selection'),game_files=stages.get('game_files'),exit=s.get('exit_code'),outcome=s.get('outcome'),tree=s.get('tree_settled'),drained=s.get('output_drained'),java=javas())
    ended='crashed' if not stopped else 'came up' if arrived else 'no title'
    if ended=='crashed':
        reports=sorted([*game.glob('crash-reports/*.txt'),*game.glob('hs_err*.log')],key=lambda f:f.stat().st_mtime)
        said=reports[-1].read_text(encoding='utf8',errors='replace') if reports else text
        rows=[l.strip()[:260] for l in said.splitlines() if re.search('Exception|Error|Caused by|Description|Problematic|Mixin apply|requires',l) and not re.search('token|session|--username',l,re.I)]
        again=app.quiet(iid); emit('crash',again=again,label=label,exit=s.get('exit_code'),after=elapsed(),report=reports[-1].name if reports else None,rows=rows[:14])
        if reports:(out/(label+'.crash.txt')).write_text('\n'.join(l for l in said.splitlines() if not re.search('JVM Flags|token|command|java.class.path',l,re.I)),encoding='utf8')
    (out/(label+'.log')).write_text('\n'.join(l[:400] for l in text.splitlines() if not re.search('token|session|--username',l,re.I)),encoding='utf8')
    return mark,ended

try:
    app.open()
    create()
    begun=len(app.lines)
    call('launch/prepare/'+iid,'POST')
    prepared=settle(0)
    if os.environ.get('BOTH'):
        # Three starts without Axial, one after the other in a profile of their own. Then first starts, each in a new profile:
        # in turn with the launcher's whole command and without Axial. Windows writes down what a broken process was doing.
        dumps=root.parent/'dumps'; dumps.mkdir(exist_ok=True); emit('debugger',found=[str(f) for f in Path('C:/Program Files (x86)/Windows Kits/10/Debuggers').rglob('cdb.exe')])
        for name in('java.exe','javaw.exe'):
            for v in(['DumpFolder','REG_EXPAND_SZ',str(dumps)],['DumpType','REG_DWORD','2'],['DumpCount','REG_DWORD','4']):sp.run(['reg','add','HKLM\\SOFTWARE\\Microsoft\\Windows\\Windows Error Reporting\\LocalDumps\\'+name,'/v',v[0],'/t',v[1],'/d',v[2],'/f'],capture_output=True)
        def profile(name):
            other=root.parent/name; shutil.copytree(root.parent/'pack',other,copy_function=lambda a,b:(os.link if a.endswith(('.jar','.zip')) else shutil.copy2)(a,b)); (other/'options.txt').unlink(missing_ok=True); shutil.copyfile(game/'options.txt',other/'options.txt'); return other
        ends=dict(axial=[],without=[],entry=[],bare=[])
        while not taken and len(ends['axial'])<4:ends['axial'].append(play(f"axial{len(ends['axial'])+1}")[1])
        for _ in range(1200):
            if not javas():break
            sleep(.5)
        app.close(); other=profile('without')
        if os.environ['BOTH']=='1':
            for n in(1,2,3):ends['without'].append(direct(f'without{n}',other)); sleep(3)
        n=0
        while monotonic()-start<45*60:
            n+=1
            for kind in('entry','bare') if n%2 else ('bare','entry'):
                here=profile(f'{kind}{n}'); ends[kind].append(direct(f'{kind}{n}',here,kind=='entry',True)); sleep(1); shutil.rmtree(here,ignore_errors=True)
                if ends[kind][-1]=='came up':(out/f'{kind}{n}.log').unlink(missing_ok=True)
            from collections import Counter
            emit('count',n=n,**{k:dict(Counter(v)) for k,v in ends.items()},dumps=sorted(f.name for f in dumps.iterdir()))
        emit('result',id=pack['id'],prepared=prepared,ends=ends); sys.exit(0)
    if os.environ.get('REPEAT'):
        # Only the linked start, many times. Windows writes down what a damaged process was doing.
        from collections import Counter
        ends=Counter(); dumps=out/'dumps'; dumps.mkdir(exist_ok=True)
        if host.win:
            for name in('java.exe','javaw.exe'):
                for v in(['DumpFolder','REG_EXPAND_SZ',str(dumps)],['DumpType','REG_DWORD','1'],['DumpCount','REG_DWORD','8']):sp.run(['reg','add','HKLM\\SOFTWARE\\Microsoft\\Windows\\Windows Error Reporting\\LocalDumps\\'+name,'/v',v[0],'/t',v[1],'/d',v[2],'/f'],capture_output=True)
        for n in range(int(os.environ['REPEAT'])):
            for _ in range(1200):
                if not javas() and not (root/'compiled/workspace').is_dir():break
                sleep(.5)
            if n and how!='original_prelinked':
                # After a crash the launcher stays with the original start until something changed.
                (game/'config').mkdir(exist_ok=True); (game/'config'/f'trial-{n}.txt').write_text('trial'); mark=len(app.lines); call('launch/prepare/'+iid,'POST'); settle(mark)
            _,ended=play(f'linked{n}'); how=json.loads((out/f'linked{n}.json').read_text(encoding='utf8')); how=next((x['result'] for x in how.get('stages',[]) if x['stage']=='runtime_selection'),None)
            ends[f'{how} {ended}']+=1; emit('count',n=n,ends=dict(ends),dumps=sorted(p.name for p in dumps.iterdir()))
            if ended=='came up' and n:
                for f in out.glob(f'linked{n}.*'):f.unlink()
            if monotonic()-start>5000 or ends['original_prelinked crashed']>=3:break
        emit('result',id=pack['id'],prepared=prepared,ends=dict(ends)); app.close(); sys.exit(0)
    mark,ended=play('linked')
    result=dict(prepared=prepared,linked=ended)
    if ended!='came up':
        patch(auto_optimize=False); sleep(3)
        _,ended=play('plain'); result['plain']=ended
        if ended=='came up':
            patch(auto_optimize=True); mark=len(app.lines); call('launch/prepare/'+iid,'POST'); settle(mark)
            _,ended=play('again'); result['again']=ended
    emit('result',id=pack['id'],**result)
    app.close()
except Exception as e:
    import traceback
    emit('failure',error=str(e)[:400],where=[(Path(x.filename).name,x.lineno) for x in traceback.extract_tb(e.__traceback__)])
    sys.exit(1)
finally:
    app.close()
    (out/'timing.log').write_text('\n'.join(l for l in app.lines if 'elapsed_us' in l),encoding='utf8')
