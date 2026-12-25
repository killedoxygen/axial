"""force.py <component> <seconds> <rounds>: fetches the Java a game gets and runs Force with it."""
import hashlib,json,os,re,subprocess,sys,time,urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
component,seconds,rounds=sys.argv[1],sys.argv[2],int(sys.argv[3])
here=Path(__file__).resolve().parent; work=Path(os.environ['RUNNER_TEMP']).resolve()/'force'; java=work/'java'; work.mkdir(exist_ok=True)
def get(url):
    for n in range(5):
        try:return urllib.request.urlopen(url,timeout=60).read()
        except Exception:time.sleep(2*n+1)
    raise SystemExit('no '+url)
every=json.loads(get('https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json'))
entry=every['windows-x64' if os.name=='nt' else 'linux'][component][0]; print(component,entry['version']['name'],flush=True)
files=json.loads(get(entry['manifest']['url']))['files']
def fetch(item):
    name,f=item; to=java/name
    if f['type']!='file':return
    to.parent.mkdir(parents=True,exist_ok=True); b=get(f['downloads']['raw']['url']); assert hashlib.sha1(b).hexdigest()==f['downloads']['raw']['sha1']; to.write_bytes(b)
    if f.get('executable'):to.chmod(0o755)
with ThreadPoolExecutor(16) as pool:list(pool.map(fetch,files.items()))
for name,f in files.items():
    if f['type']=='link' and os.name!='nt':(java/name).parent.mkdir(parents=True,exist_ok=True); (java/name).symlink_to(f['target'])
# Short methods of the kind that a game has thousands of.
kinds=['static Object m%d(Object o){return o==null?null:(Integer)o;}','static int m%d(Object o){return ((Integer)o).intValue();}','static boolean m%d(Object o){return o instanceof Comparable;}',
 'static int m%d(Object o){return o.hashCode();}','static boolean m%d(Object o){return o==K;}','static int m%d(Object o){return Math.max(3,((Comparable)o).compareTo(K));}']
methods=[kinds[i%len(kinds)]%i for i in range(240)]
(work/'Work.java').write_text('public class Work implements Runnable{static final Integer K=700;static Object s;public void run(){'+''.join(f'for(int i=0;i<40;i++)s=m{i}(K);' for i in range(240))+'}'+'\n'.join(methods)+'}')
out=work/'o'; boot=work/'boot'; out.mkdir(exist_ok=True); boot.mkdir(exist_ok=True)
javac=str(Path(os.environ['JAVA_HOME_21_X64'])/'bin'/'javac')
subprocess.run([javac,'--release','17','-nowarn','-d',str(boot),str(here/'jdk/test/whitebox/WhiteBox.java')],check=True)
subprocess.run([javac,'--release','17','-nowarn','-cp',str(boot),'-d',str(out),str(work/'Work.java'),str(here/'Force.java')],check=True)
exe=str(java/'bin'/('java.exe' if os.name=='nt' else 'java'))
for n in range(rounds):
    for how,pause,more in(('level','1000',[]),('none','1000',[]),('thresholds','1000',[]),('level','1000',['-XX:-UseTypeSpeculation']),('level','100000',[])):
        d=work/f'{how}{pause}{len(more)}{n}'; d.mkdir(); began=time.time()
        r=subprocess.run([exe,'-Xmx1g','-XX:+UnlockDiagnosticVMOptions','-XX:+WhiteBoxAPI','-Xbootclasspath/a:'+str(boot),*more,'-cp',str(out),'Force',how,seconds,pause,str(out)],cwd=d,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True,errors='replace',timeout=int(seconds)+120)
        said=[l for l in r.stdout.splitlines() if 'classes ' in l]; frame=''
        for f in d.glob('hs_err*.log'):
            t=f.read_text(errors='replace'); m=re.search(r'Problematic frame:\n# (.*)',t); s=re.search(r'\n(# +(?:SIG|EXCEPTION|Internal|fatal|guarantee).*)',t); frame=(s.group(1) if s else '')+' | '+(m.group(1) if m else '')
            c=re.search(r'Current CompileTask:\n(.*)\n?(.*)',t); frame+=' | '+' '.join((c.group(1),c.group(2)))[:120] if c else ''
        print(json.dumps(dict(java=component,os=os.name,how=how,pause=pause,more=more,round=n,exit=r.returncode,seconds=round(time.time()-began,1),last=said[-1][-60:] if said else r.stdout[-300:],frame=frame)),flush=True)
