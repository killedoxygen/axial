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
loops=['static int m%d(int[] x,int n){int s=0;for(int i=0;i<x.length;i++)s+=x[i];return s;}','static int m%d(int[] x,int n){int s=0;for(int i=0;i<n;i++)for(int j=0;j<n;j++)s+=x[i]*x[j];return s;}',
 'static int m%d(int[] x,int n){int s=0;for(int i=0;i<n;i++)s+=F.length*i+x[n-1-i];return s;}','static int m%d(int[] x,int n){int s=0;int i=n;do{s+=x[--i];if(x[i]<0)s--;}while(i>0);return s;}',
 'static int m%d(int[] x,int n){int s=0;for(int i=0;i<n;i++){if(i<x.length)s+=x[i];else s++;}return s;}','static int m%d(int[] x,int n){int s=0;for(int i=1;i<n;i++)s+=x[i-1]-x[i];return s;}']
(work/'Loops.java').write_text('public class Loops implements Runnable{static int[] F={1,2,3,4,5,6,7,8};static int E;static boolean k;public void run(){int s=0;'+''.join(f's+=m{i}(F,8);' for i in range(240))+'if(!k){E=s;k=true;}else if(s!=E)throw new Error("wrong sum "+s+" for "+E);}'+'\n'.join(loops[i%len(loops)]%i for i in range(240))+'}')
out=work/'o'; boot=work/'boot'; out.mkdir(exist_ok=True); boot.mkdir(exist_ok=True)
javac=str(Path(os.environ['JAVA_HOME_21_X64'])/'bin'/'javac')
subprocess.run([javac,'--release','8','-nowarn','-d',str(boot),*map(str,here.glob('*/*/WhiteBox.java')),*map(str,here.glob('*/*/*/WhiteBox.java'))],check=True)
subprocess.run([javac,'--release','8','-nowarn','-cp',str(boot),'-d',str(out),str(work/'Work.java'),str(work/'Loops.java'),str(here/'Force.java')],check=True)
exe=str(java/'bin'/('java.exe' if os.name=='nt' else 'java'))
for n in range(rounds):
    room=['-XX:+UnlockExperimentalVMOptions','-XX:SpecTrapLimitExtraEntries=0']
    cases=dict(gap=[('level','1000',room,'Work')],
               last=[('feedback','1000',[],'Work'),('feedback','1000',[],'Loops'),('level','1000',room,'Loops')],
               first=[('level','1000',[],'Work'),('none','1000',[],'Work'),('thresholds','1000',[],'Work'),('level','1000',room,'Work')],
               loops=[('level','1000',room,'Work'),('level','1000',room,'Loops'),('none','1000',[],'Loops'),('thresholds','1000',[],'Loops'),('level','100000',room,'Loops')])
    for how,pause,more,which in cases[sys.argv[4]]:
        d=work/f'{how}{pause}{len(more)}{which}{n}'; d.mkdir(); began=time.time()
        r=subprocess.run([exe,'-Xmx1g','-XX:+UnlockDiagnosticVMOptions','-XX:+WhiteBoxAPI','-Xbootclasspath/a:'+str(boot),*more,'-cp',str(out),'Force',how,seconds,pause,str(out),which],cwd=d,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True,errors='replace',timeout=int(seconds)+120)
        said=[l for l in r.stdout.splitlines() if 'classes ' in l]; frame=''
        for f in d.glob('hs_err*.log'):
            t=f.read_text(errors='replace'); m=re.search(r'Problematic frame:\n# (.*)',t); s=re.search(r'\n(# +(?:SIG|EXCEPTION|Internal|fatal|guarantee).*)',t); frame=(s.group(1) if s else '')+' | '+(m.group(1) if m else '')
            c=re.search(r'Current CompileTask:\n(.*)\n?(.*)',t); frame+=' | '+' '.join((c.group(1),c.group(2)))[:120] if c else ''
            s=re.search(r'\nNative frames:.*\n((?:.+\n){1,9})',t); frame+=' || '+' < '.join(l[3:110].strip() for l in s.group(1).splitlines()) if s else ''
        if r.returncode==3:frame=' '.join(l for l in r.stdout.splitlines() if 'rror' in l or 'xception' in l)[:300]
        print(json.dumps(dict(java=component,os=os.name,how=how,pause=pause,more=more,which=which,round=n,exit=r.returncode,seconds=round(time.time()-began,1),last=said[-1][-60:] if said else r.stdout[-300:],frame=frame)),flush=True)
