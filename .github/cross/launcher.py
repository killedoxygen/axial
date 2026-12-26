"""One launcher of a hosted check, driven over its own interface. What changes by itself arrives in one stream."""
from pathlib import Path
import json, os, re, shutil, subprocess as sp, sys, threading, urllib.error, urllib.request
from time import sleep, monotonic
import host

SOURCES=dict(vanilla='vanilla',forge='net.minecraftforge',neoforge='net.neoforged',fabric='net.fabricmc.fabric-loader',quilt='org.quiltmc.quilt-loader')
def clean(line):return re.sub(r'\x1b\[[0-9;]*m','',line.strip())[:500]
class Refused(RuntimeError):pass
class Launcher:
    def __init__(self,exe,root,emit):
        self.exe,self.root,self.emit=exe,root,emit; self.lines=[]; self.base=self.cap=self.proc=None; self.parts={}; self.initial=set(host.inventory())
    def javas(self):return sorted(set(host.inventory())-self.initial)
    def open(self):
        env={k:v for k,v in os.environ.items() if not re.search('TOKEN|SECRET|PASSWORD|ACTIONS_|GITHUB_|^INPUT_|^RUNNER_|^JAVA_HOME|^JDK_',k,re.I)}
        env.update(AXIAL_PROFILE=str(self.root),NO_COLOR='1',RUST_LOG='axial_api=info,axial_app=debug,axial_minecraft=info')
        opts={}
        if host.win:
            si=sp.STARTUPINFO(); si.dwFlags|=sp.STARTF_USESHOWWINDOW; opts.update(creationflags=sp.CREATE_NEW_CONSOLE,startupinfo=si)
        command=[sys.executable,host.__file__,'console',self.exe] if host.win else [self.exe]
        self.base=self.cap=None; self.parts={}
        self.proc=sp.Popen(command,stdin=sp.PIPE if host.win else sp.DEVNULL,stderr=sp.STDOUT,stdout=sp.PIPE,env=env,**opts)
        def output():
            for raw in self.proc.stdout:
                line=clean(raw.decode('utf8','replace')); match=re.search(r'http://127\.0\.0\.1:\d+',line)
                if match and not self.base:self.base=match[0]
                self.lines.append(line)
                if re.search('launch::(ahead|linking|tool)|prepared=|original classes|WARN|ERROR|panicked|blocked|newer Java|rejected',line) and not re.search('capability|password|token|command.line|://|bearer',line,re.I):self.emit('api',line=line)
        self.reader=threading.Thread(target=output,daemon=True); self.reader.start()
        for _ in range(500):
            if self.base or self.proc.poll()!=None:break
            sleep(.1)
        if not self.base:raise RuntimeError('No listener, exit '+str(self.proc.poll()))
        self.cap=self.api('transport/bootstrap','POST')['capability']
        threading.Thread(target=self.listen,args=(self.proc,),daemon=True).start()
        acc=self.api('accounts')
        if not acc['accounts']:self.api('accounts/offline','POST',dict(username='LabUser',expected_selection_revision=acc['selection_revision']))
        self.api('config','PUT',dict(onboarding_done=True,music_enabled=False,discord_rpc_enabled=False,telemetry_enabled=False))
        self.emit('ready')
    def headers(self):return {'Origin':self.base,'Content-Type':'application/json',**({'X-Axial-Capability':self.cap} if self.cap else {})}
    def listen(self,proc):
        """Each part always arrives whole, so a connection that ended is simply opened again."""
        while self.proc is proc and proc.poll()==None:
            try:
                with urllib.request.urlopen(urllib.request.Request(self.base+'/api/v1/events',headers=self.headers()),timeout=90) as r:
                    for raw in r:
                        if raw.startswith(b'data:'):
                            row=json.loads(raw[5:]); self.parts[row['part']]=row['value']
            except (OSError,ValueError):sleep(.3)
    def part(self,name):
        for _ in range(300):
            if name in self.parts:return self.parts[name]
            sleep(.1)
        raise TimeoutError('no '+name+' in the stream')
    def api(self,path,method='GET',data=None):
        req=urllib.request.Request(self.base+'/api/v1/'+path,method=method,headers=self.headers(),data=None if data is None else json.dumps(data).encode())
        for last in(False,True):
            try:
                with urllib.request.urlopen(req,timeout=150) as r:
                    body=r.read(); return json.loads(body) if body and 'json' in r.headers.get('Content-Type','') else None
            except urllib.error.HTTPError as err:raise Refused(f'{method} {path} {err.code} '+err.read().decode(errors='replace')[:320]) from None
            except (ConnectionError,urllib.error.URLError):
                if last or method!='GET':raise
                sleep(.3)
    def close(self):
        if not self.proc:return
        t=monotonic(); proc=self.proc
        try:
            if proc.poll()==None:host.interrupt(proc)
            proc.wait(timeout=45)
        except sp.TimeoutExpired:pass
        finally:
            if proc.poll()==None:self.emit('interruption'); proc.kill(); proc.wait()
            self.reader.join(5); self.proc=None
            self.emit('exit',code=proc.returncode,seconds=round(monotonic()-t,3),java=self.javas())

    def instance(self,iid):
        for _ in range(300):
            row=next((i for i in self.part('library')['instances'] if i['id']==iid),None)
            if row:return row
            sleep(.1)
        raise TimeoutError('instance not in the library')
    def session(self,sid,iid=None):
        """The list has one game for each instance, so a second start takes the place of the first."""
        for _ in range(100):
            all_=self.part('sessions'); row=next((s for s in all_ if s['session_id']==sid),None) or next((s for s in all_ if s['instance_id']==iid and not s['view_model']['terminal']),None)
            if row:return row
            sleep(.1)
        row=next((s for s in self.part('sessions') if s['instance_id']==iid),None)
        if row:return row
        raise TimeoutError('game not in the list')
    def quiet(self,iid):
        """After a crash: ends a start that the launcher made by itself. Returns whether there was one."""
        found=False
        for n in range(240):
            row=next((s for s in self.part('sessions') if s['instance_id']==iid),None)
            if (not row or row['view_model']['terminal']) and (n>25 or found) and not self.javas():break
            if row and not row['view_model']['terminal'] and row['stop_allowed']:
                found=True
                try:self.api('launch/'+row['session_id']+'/kill','POST')
                except RuntimeError:pass
            sleep(.2)
        return found
    def create(self,loader,version,build='',**settings):
        source=SOURCES[loader]
        for attempt in range(3):
            try:
                view=self.api('instances/create-view?source='+source); row=next((v for v in view['versions'] if v['minecraft_version_id']==version),None)
                if not row or not row['create_enabled']:raise ValueError('version unavailable')
                sel=row['selection_id']
                if loader!='vanilla':
                    builds=self.api('instances/create-view/loader-builds?source='+source+'&minecraft_version='+version)['builds']
                    chosen=next((b for b in builds if build and re.search(r'(?<![\d.])'+re.escape(build)+r'(?![\d.])',json.dumps(b))),None) or next((b for b in builds if b.get('recommended')),builds[0])
                    self.emit('build',label=chosen['label']); sel=chosen['selection_id']
                break
            except Exception as e:
                self.emit('catalog',error=str(e))
                if attempt==2:raise
                sleep(6)
        return self.api('instances','POST',dict(name=f'Trial {monotonic()}',selection_id=sel,icon='stack',**settings))['id']
    def install(self,iid,limit):
        for attempt in range(3):
            sleep(1)
            for n in range(limit):
                q=self.part('installs')
                if not q.get('active') and not q.get('items'):break
                if n%30==0:self.emit('queue',label=(q.get('active') or {}).get('label'))
                sleep(1)
            else:
                self.emit('stuck',queue=json.dumps(q)[:900],log=[re.sub(r'https?://\S+','(address)',l)[:220] for l in self.lines if not re.search('token|password|secret|capability|bearer|command.line',l,re.I)][-12:])
                raise TimeoutError('installation')
            for _ in range(60):
                i=self.instance(iid)
                if i['launch_action']['primary_action']=='launch':break
                sleep(.5)
            self.emit('installation',action=i['launch_action'],version=i['version_id'])
            if i['launch_action']['primary_action']=='launch':return
            self.emit('install_failed',failures=[f.get('failure_view_model') for f in q.get('failures',[])])
            t=i.get('install_target')
            if attempt==2 or not t:raise ValueError('not installed')
            sleep(20); self.api('install/queue','POST',dict(kind='loader',component_id=t['loader']['component_id'],build_id=t['loader']['build_id']) if t.get('loader') else dict(kind='vanilla',version_id=t['version_id']))
    def patch(self,iid,**settings):self.api('instances/'+iid,'PUT',settings); self.emit('settings',**settings)
