"""What the classes of a running game have collected, and what a start lacks that two others both have."""
from pathlib import Path
import gzip, os, re, subprocess as sp, zipfile
here=Path(__file__).resolve().parent; java=Path(os.environ.get('JAVA_HOME_21_X64','.'))/'bin'; end='.exe' if os.name=='nt' else ''

def write(pid,path,lab):
    """The living objects of each class, then the agent. The game is worth nothing after that."""
    jar=lab/'kept.jar'
    if not jar.exists():
        to=lab/'kept'; to.mkdir(); sp.run([java/('javac'+end),'-nowarn','--release','8','-d',to,here/'kept/Kept.java'],check=True)
        with zipfile.ZipFile(jar,'w') as z:
            z.writestr('META-INF/MANIFEST.MF','Manifest-Version: 1.0\nAgent-Class: Kept\nCan-Redefine-Classes: true\n\n')
            for f in to.rglob('*.class'):z.write(f,f.name)
    alive=sp.run([java/('jcmd'+end),str(pid),'GC.class_histogram'],capture_output=True,timeout=120).stdout.decode(errors='replace')
    r=sp.run([java/('java'+end),here/'kept/Attach.java',str(pid),jar,path],capture_output=True,timeout=200); said=(r.stdout+r.stderr).decode(errors='replace').strip()[-300:]
    rows=re.findall(r'(?m)^\s*\d+:\s+(\d+)\s+\d+\s+(\S+)',alive)
    with gzip.open(f'{path}.alive.gz','wt',encoding='utf8') as f:f.write(''.join(f'#alive\t{n}\t{c}\n' for c,n in rows))
    return dict(done=path.exists(),alive=len(rows),**(dict(said=said) if said else {}))

def same(t):
    """Names that Java or a loader makes up anew in every start."""
    t=re.sub(r'\$\$Lambda[^\s\]\[=;:"]*|\$axial\$[^\s\]\[=;:"]*','$$Lambda',t); t=re.sub(r'(EventHandler)_\d+_',r'\1_#_',t); t=re.sub(r'@[0-9a-f]{4,}\b|\b0x[0-9a-f]+','',t); t=re.sub(r'\$Proxy\d+|Accessor\d+','$Made',t); t=re.sub(r'(\$Anonymous\$)[0-9a-f#]+|(generated\.\w+_)\w{5}\b',r'\1\2',t)
    return re.sub(r'instances[\\/]+[\w-]+','instances/I',re.sub(r'\d{9,}','#',t))
known={}
def read(path):
    all={}
    for file in(path,Path(f'{path}.alive.gz')):
        with gzip.open(file,'rt',encoding='utf8',errors='replace') as f:
            for l in f:
                key,said,n=l.rstrip('\n').rsplit('\t',2) if l.count('\t')>2 else l.rstrip('\n').split('\t')
                key=known.get(key) or known.setdefault(key,same(key)); said=known.get(said) or known.setdefault(said,same(said)); row=all.setdefault(key,{}); row[said]=row.get(said,0)+int(n)
    return all

# What changes classes itself has less to do in a prepared start, and Java's own objects say nothing about the game.
TOOLS=re.compile(r'\[*L?(org\.spongepowered\.|net\.fabricmc\.(loader|tinyremapper|mappingio|accesswidener|classtweaker)|org\.quiltmc\.(loader|parsers)|org\.objectweb\.asm|com\.llamalad7\.mixinextras|com\.bawnorton\.mixinsquared|oshi\.|java\.|javax\.|sun\.|jdk\.|com\.sun\.|axial\.|cpw\.mods\.(modlauncher|securejarhandler|bootstraplauncher|jarhandling|cl|niofs)|net\.minecraft\.launchwrapper|org\.sinytra\.(adapter|connector\.transformer)|reloc\.net\.minecraftforge|org\.openjdk\.nashorn|net\.neoforged\.(accesstransformer|art|srgutils|coremod)|net\.minecraftforge\.(accesstransformer|coremod|srgutils|fart|eventbus\.Names|fml\.common\.asm)|com\.google\.gson|(\w+\.)*Axial[A-Z])|^\[*[BCDFIJSZ]$')
def idle(kind,key,thing):
    if key[0]!='#':return '$$Lambda' in key or bool(TOOLS.match(key))
    # A class can be loaded earlier or stand ready in more places. Lambdas share classes there.
    return key=='#loaded' or key=='#ready' and (kind=='more' or '$$Lambda' in thing) or bool(TOOLS.match(thing))

def compare(a,b,other):
    """Rows of (what, class and field, thing, plain, other). Where the two plain starts agree, every difference counts; elsewhere only what is gone altogether."""
    rows=[]; noisy=0
    for key in sorted(a.keys()|b.keys()|other.keys()):
        if key=='#run':continue
        x,y,z=a.get(key,{}),b.get(key,{}),other.get(key,{})
        if x==y and x==z or '#more' in x or '#more' in z:continue
        firm=x==y or key.startswith('#'); noisy+=not firm
        for t in x.keys()|y.keys()|z.keys():
            p,q,n=x.get(t,0),y.get(t,0),z.get(t,0)
            if p!=q or p==n:continue
            if (firm or n==0) and not idle('missing' if n<p else 'more',key,t):rows.append(('missing' if n<p else 'more',key,t,p,n))
    return rows,noisy
def members(path):
    """Class → its members. Mixin numbers what it adds anew in every start."""
    with gzip.open(f'{path}.has.gz','rt',encoding='utf8',errors='replace') as f:
        found={}
        for c,*its in(l.rstrip('\n').split('\t') for l in f):
            # Several classes without a name of their own can get the same one here, so their members go together.
            found.setdefault(re.sub(r'(synthetic\.args\.Args)\$\d+',r'\1$N',same(c)),set()).update(re.sub(r'\$\w{3}\d{3}\$','$#$',re.sub(r'\bmd[0-9a-f]{6,}\$(.*)\$[0-9a-f]+/',r'\1/',re.sub(r'_\$md\$[0-9a-f]{6}\$[0-9a-f]+/','/',re.sub(r'mixinextras\$bridge\$\S*?\$','',m)))) for m in its)
        return found
def without(a,b,other):
    """(class, member) that both plain starts have and the other one lacks, for classes that it has loaded."""
    a,b,z=members(a),members(b),members(other)
    return [(c,m) for c in sorted(a.keys()&b.keys()&z.keys()) if '#broke' not in z[c] and '#' not in c for m in sorted((a[c]&b[c])-z[c])],len(z)
if __name__=='__main__':
    # kept.py <plain> <plain> <other>
    import sys; rows,noisy=compare(*(read(Path(p)) for p in sys.argv[1:4])); print(len(rows),'rows; fields that differ by themselves:',noisy)
    for r in rows:print(*r,sep='\t')
