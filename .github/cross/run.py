from pathlib import Path
import json, os, re, shutil, subprocess as sp, sys, threading, time, urllib.error, urllib.parse, urllib.request, uuid
from time import sleep, monotonic
import fixtures, host, study

case=sys.argv[1]
unicode_path=case.startswith('wide-')
spaced=case.startswith('space-')
case=case.removeprefix('wide-').removeprefix('space-')
kind=os.environ['KIND']
out=Path('results').resolve()/kind
out.mkdir(exist_ok=True,parents=True)
root=Path(os.environ['RUNNER_TEMP']).resolve()/('Größe Spiele' if unicode_path else 'Game Files' if spaced else 'Lab')/kind/'game'
root.mkdir(parents=True)
exe=Path('bin-'+('two' if kind=='off' else kind)).resolve()/('axial-api'+('.exe' if host.win else ''))
start=monotonic()
def emit(kind,**details):
    row=json.dumps(dict(t=round(monotonic()-start,3),event=kind,**details),ensure_ascii=False)
    print(row[:550],flush=True)
    with (out/'run.jsonl').open('a',encoding='utf8') as f:f.write(row+'\n')

emit('begin',case=case,unicode=unicode_path,host=sys.platform,freeMB=shutil.disk_usage(root).free>>20)

loader,version=case.split('+')[0].split('-')
large='+' in case
pack=json.loads(Path(__file__).with_name('packs.json').read_text()).get(case,{}) if large else {}
source=dict(vanilla='vanilla',forge='net.minecraftforge',neoforge='net.neoforged',fabric='net.fabricmc.fabric-loader',quilt='org.quiltmc.quilt-loader')[loader]
if not (root.parent/'verified').exists():fixtures.mods(case,root.parent/'verified',emit)
initial=set(host.inventory())
def javas():return sorted(set(host.inventory())-initial)
def files():return sorted(p.relative_to(root/'compiled').as_posix() for p in (root/'compiled').rglob('*') if p.is_file() and 'workspace' not in p.parts)
def clean(line):
    return re.sub(r'\x1b\[[0-9;]*m','',line.strip())[:500]
class Launcher:
    def __init__(self):
        self.lines=[]
        self.base=None
        self.cap=None
        self.proc=None
    def open(self):
        self.base=self.cap=None
        env={k:v for k,v in os.environ.items() if not re.search('TOKEN|SECRET|PASSWORD|ACTIONS_|GITHUB_|^INPUT_|^RUNNER_|^JAVA_HOME|^JDK_',k,re.I)}
        env.update(AXIAL_PROFILE=str(root),NO_COLOR='1',RUST_LOG='axial_api=info,axial_app=debug,axial_minecraft=info')
        opts={}
        if host.win:
            si=sp.STARTUPINFO()
            si.dwFlags|=sp.STARTF_USESHOWWINDOW
            opts.update(creationflags=sp.CREATE_NEW_CONSOLE,startupinfo=si)
        command=[sys.executable,host.__file__,'console',exe] if host.win else [exe]
        self.proc=sp.Popen(command,stdin=sp.PIPE if host.win else sp.DEVNULL,stderr=sp.STDOUT,stdout=sp.PIPE,env=env,**opts)
        def output():
            for raw in self.proc.stdout:
                line=clean(raw.decode('utf8','replace'))
                match=re.search(r'http://127\.0\.0\.1:\d+',line)
                if match and not self.base:self.base=match[0]
                self.lines.append(line)
                if re.search('launch::(ahead|linking|tool)|prepared=|original classes|WARN|ERROR|panicked|blocked|newer Java|rejected',line) and ('PROBE' in line or not re.search('capability|password|token|command.line|://|bearer',line,re.I)):
                    emit('api',line=line)
        self.reader=threading.Thread(target=output,daemon=True)
        self.reader.start()
        for _ in range(500):
            if self.base or self.proc.poll()!=None:break
            sleep(.1)
        if not self.base:raise RuntimeError('No listener, exit '+str(self.proc.poll()))
        self.cap=self.api('transport/bootstrap','POST')['capability']
        self.follow()
        if self.api('status').get('setup_required'):self.api('setup/init','POST',{})
        acc=self.api('accounts')
        if not acc['accounts']:self.api('accounts/offline','POST',dict(username='LabUser',expected_selection_revision=acc['selection_revision']))
        cfg=self.api('config')
        if not cfg['onboarding_done']:self.api('config','PUT',dict(**({} if self.live else dict(expected_revision=cfg['revision'])),onboarding_done=True,music_enabled=False,discord_rpc_enabled=False,telemetry_enabled=False))
        emit('ready')
    def close(self):
        if not self.proc:return
        t=monotonic()
        try:
            if self.proc.poll()==None:host.interrupt(self.proc)
            self.proc.wait(timeout=45)
        finally:
            if self.proc.poll()==None:
                emit('interruption')
                self.proc.kill()
                self.proc.wait()
            self.reader.join(5)
            elapsed=round(monotonic()-t,3)
            emit('exit',code=self.proc.returncode,seconds=elapsed,java=javas())
            self.proc=None
    def follow(self):
        # Newer builds tell everything that changes through one stream. Older ones answer each question.
        self.live={}
        req=urllib.request.Request(self.base+'/api/v1/events',headers={'Origin':self.base,'X-Axial-Capability':self.cap})
        try:stream=urllib.request.urlopen(req,timeout=150)
        except urllib.error.HTTPError as err:
            if err.code==404:return
            raise
        live=self.live
        def read():
            try:
                for raw in stream:
                    if raw.startswith(b'data:'):
                        change=json.loads(raw[5:])
                        if change['part']=='library':
                            for i in change['value']['instances']:
                                action=i['launch_action']
                                action['launchable']=action['state_id']=='ready' and action['primary_action']=='launch'
                                i.update(status_detail=action['label'],java_major=None,mods_count=None)
                        live[change['part']]=change['value']
            except (OSError,ValueError):pass
        threading.Thread(target=read,daemon=True).start()
        for _ in range(300):
            if {'installs','library','sessions'}<=set(live):return
            sleep(.05)
        raise RuntimeError('No events')
    def known(self,path):
        parts=path.split('/')
        if path=='install/queue':return self.live['installs']
        if parts[0]=='launch' and parts[-1]=='status':return next(s for s in self.live['sessions'] if s['session_id']==parts[1])
        if path=='instances':return self.live['library']
        if parts[0]=='instances' and len(parts)==2 and '?' not in path and parts[1]!='create-view':return next(i for i in self.live['library']['instances'] if i['id']==parts[1])
    def api(self,path,method='GET',data=None):
        if method=='GET' and getattr(self,'live',None):
            for _ in range(200):
                try:found=self.known(path)
                except StopIteration:sleep(.05)
                else:break
            else:raise RuntimeError('unknown '+path)
            if found is not None:return found
        headers={'Origin':self.base,'Content-Type':'application/json'}
        if self.cap:headers['X-Axial-Capability']=self.cap
        req=urllib.request.Request(self.base+'/api/v1/'+path,method=method,headers=headers,data=None if data is None else json.dumps(data).encode())
        try:
            with urllib.request.urlopen(req,timeout=150) as r:
                body=r.read()
                return json.loads(body) if body and 'json' in r.headers.get('Content-Type','') else None
        except urllib.error.HTTPError as err:
            msg=err.read().decode(errors='replace')[:320]
            raise RuntimeError(f'{method} {path} {err.code} {msg}') from None

app=Launcher()
replay={}
def call(*args):
    try:return app.api(*args)
    except (ConnectionError,urllib.error.URLError):
        if len(args)!=1:raise
        sleep(.3)
        return app.api(*args)
def current():return call('instances/'+iid)
def patch(**settings):
    call('instances/'+iid,'PUT',dict(**({} if app.live else dict(expected_revision=current()['revision'])),**settings))
    emit('settings',**settings)

def create():
    global iid, game
    for attempt in range(3):
        try:
            view=call('instances/create-view?source='+source)
            row=next((v for v in view['versions'] if v['minecraft_version_id']==version),None)
            if not row or not row['create_enabled']:raise ValueError('version unavailable')
            sel=row['selection_id']
            if loader!='vanilla':
                builds=call('instances/create-view/loader-builds?source='+source+'&minecraft_version='+version)['builds']
                build=next((b for b in builds if pack.get('build') and b['label'].endswith(pack['build']) or not pack.get('build') and b.get('recommended')),builds[0])
                emit('build',label=build['label'])
                sel=build['selection_id']
            break
        except Exception as e:
            emit('catalog',error=str(e))
            if attempt==2:raise
            sleep(6)
    result=call('instances','POST',dict(name='Trial',selection_id=sel,icon='stack',auto_optimize=kind!='off',**({} if app.live else dict(accent=''))))
    iid=result['id']
    game=root/'instances'/iid
    game.mkdir(exist_ok=True,parents=True)
    mods=root.parent/'verified'
    if mods.exists():shutil.copytree(mods,game if case.endswith('+large') else game/'mods',dirs_exist_ok=True)
    if version in ('1.20.1','1.21.1','26.4.1'):
        data={'1.20.1':3465,'1.21.1':3955,'26.4.1':3955}[version]
        own=(game/'options.txt').read_text(encoding='utf8').splitlines() if case.endswith('+large') else []
        if own:(game/'options.txt').write_text('\n'.join([l for l in own if not re.match('onboardAccessibility|pauseOnLostFocus|tutorialStep|fullscreen',l)]+['onboardAccessibility:false','pauseOnLostFocus:false','tutorialStep:none','fullscreen:false',''] ),encoding='utf8')
        else:(game/'options.txt').write_text(f'version:{data}\nonboardAccessibility:false\nrenderDistance:5\nsimulationDistance:5\npauseOnLostFocus:false\ntutorialStep:none\n')
    for attempt in range(3):
        sleep(1)
        for n in range(720):
            q=call('install/queue')
            if not q.get('active') and not q.get('items'):break
            if n%30==0:emit('queue',label=(q.get('active') or {}).get('label'))
            sleep(1)
        else:raise TimeoutError('installation')
        i=current()
        for _ in range(60):
            if i['launch_action']['state_id']!='blocked':break
            sleep(1)
            i=current()
        emit('installation',launchable=i['launch_action']['launchable'],detail=i['status_detail'],major=i['java_major'],mods=i['mods_count'],action=i['launch_action'])
        if i['launch_action']['launchable']:return
        stage=root/'cache/assets'
        emit('install_failed',failures=[f['failure_view_model'] for f in q.get('failures',[])],canonical=(root/'assets').exists(),staged=sum(1 for f in stage.glob('objects/*/*')),indexes=[f.name for f in stage.glob('indexes/*')])
        t=i.get('install_target')
        if attempt==2 or not t:raise ValueError('not installed')
        sleep(20)
        body=dict(kind='loader',component_id=t['loader']['component_id'],build_id=t['loader']['build_id']) if t.get('loader') else dict(kind='vanilla',version_id=t['version_id'])
        call('install/queue','POST',body)

def settle(mark,limit=300):
    start=monotonic()
    first_false=None
    while monotonic()-start<limit:
        for line in app.lines[mark:]:
            if 'Launch preparation settled' in line and iid in line:
                if 'prepared=true' in line:
                    sleep(2)
                    emit('settled',prepared=True,files=files())
                    return True
                first_false=first_false or monotonic()
        if first_false and monotonic()-first_false>(90 if large else 15) and not javas():break
        if not first_false and monotonic()-start>(400 if large else 110) and not javas() and not (root/'compiled/workspace').is_dir():break
        sleep(.25)
    emit('settled',prepared=False,files=files(),java=javas())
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
    session='launch/'+s['session_id']
    pid=None
    seen={}
    last_size=-1
    text=''
    mark=len(app.lines)
    stopped=False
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
                for key,pattern in [('reload','Reloading ResourceManager'),('sound','Sound engine started|OpenAL initialized'),('joined',' joined the game')]:
                    if re.search(pattern,text,re.I):seen.setdefault(key,n)
                count=len(re.findall(r'Created: .*atlas',text,re.I))
                if count>seen.get('atlases',0):seen.update(atlases=count,last=n)
        except OSError:pass
        ready=seen.get('joined') if world else seen.get('last')
        if not world and not ready and 'boot' in seen:
            if version=='1.6.4':ready=seen['boot']+5000
            elif 'sound' in seen:ready=seen['sound']+(20000 if large else 6500)
            else:ready=seen['boot']+(150000 if large else 45000)
        if not stopped and s['stop_allowed'] and ((ready and elapsed()>=ready+(4000 if world else 20000 if large else 6800)) or elapsed()>(150000 if world else 240000 if large else 120000)):
            if pid:
                observe(pid,label)
                if label=='second':replay.update(args=study.keep(study.command(pid),root.parent/'replay'),atlases=seen.get('atlases',1))
                try:emit('screenshot',label=label,size=host.shot(pid,out/(label+'.png')))
                except Exception as e:emit('capture_error',message=str(e)[:160])
            if change:
                old=files()
                mod=root.parent/'verified/appleskin.jar'
                shutil.copyfile(mod,game/'mods'/mod.name)
                try:call('launch/prepare/'+iid,'POST')
                except Exception as e:emit('warm_request',result=str(e))
                sleep(3)
                emit('changed_live',old=old,during=files(),before_stop=call(session+'/status')['process_alive'])
            mark=len(app.lines)
            emit('stop',label=label,elapsed=elapsed(),seen=seen)
            stopped=True
            try:call(session+'/kill','POST')
            except (ConnectionError,urllib.error.URLError) as e:
                emit('stop_response_lost',error=str(e))
        if elapsed()>(400000 if large else 230000):raise TimeoutError('session did not settle')
        sleep(.05 if not stopped else .2)
        s=call(session+'/status')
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
    if (game/'crash-reports').is_dir():shutil.copytree(game/'crash-reports',out/'crash-reports',dirs_exist_ok=True)
    stages={x['stage']:[x['result'],x['duration_ms'],x['fallback_reason']] for x in report.get('stages',[])}
    emit('play',label=label,seen=seen,selection=stages.get('runtime_selection'),game_files=stages.get('game_files'),exit=s.get('exit_code'),outcome=s.get('outcome'),tree=s.get('tree_settled'),drained=s.get('output_drained'),java=javas())
    if version=='1.6.4':assets(label)
    return mark

try:
    app.open()
    create()
    if kind!='off':settle(0,1500 if large else 300)
    mark=play('first')
    if kind!='off':settle(mark,900 if large else 240)
    play('second')
    app.close()
    (root.parent/'replay.json').write_text(json.dumps(replay),encoding='utf8')
except Exception as e:
    import traceback
    emit('failure',error=str(e)[:400],where=[(Path(x.filename).name,x.lineno) for x in traceback.extract_tb(e.__traceback__)])
    sys.exit(1)
finally:
    app.close()
    (out/'timing.log').write_text('\n'.join(l for l in app.lines if 'elapsed_us' in l),encoding='utf8')
