"""Looks for a world whose path from the middle to the east crosses land. The server says how far the next ocean is."""
import os, re, subprocess as sp, sys, time
from pathlib import Path
import host
work=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'/'off'; work.mkdir(parents=True,exist_ok=True); (work/'replay.json').write_text('{"args":["x"],"atlases":1}')
import json, names
out=Path('results'); out.mkdir(exist_ok=True); version=os.environ['GAME'].split('-')[1]; java=str(Path(os.environ['JAVA_HOME_21_X64' if version!='1.16.5' else 'JAVA_HOME_17_X64'])/'bin/java')
row=next(v for v in json.loads(names.get('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'))['versions'] if v['id']==version)
jar=work/'server.jar'; jar.write_bytes(names.get(json.loads(names.get(row['url']))['downloads']['server']['url']))
BIOMES={'1.16.5':['locatebiome minecraft:'+b for b in('ocean','deep_ocean','lukewarm_ocean','cold_ocean','warm_ocean','frozen_ocean')],'1.18.2':['locatebiome #minecraft:is_ocean']}.get(version,['locate biome #minecraft:is_ocean'])
for seed in range(1,int(os.environ['ORDER'].split()[0])+1):
    d=work/f'seed{seed}'; d.mkdir(); (d/'eula.txt').write_text('eula=true\n'); (d/'server.properties').write_text(f'online-mode=false\nserver-ip=127.0.0.1\nlevel-seed={seed}\nmax-tick-time=-1\nview-distance=3\n')
    p=sp.Popen([java,'-Xmx3G','-jar',str(jar),'nogui'],cwd=d,stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.STDOUT); found=[]
    points=[(x,z) for x in range(0,2401,300) for z in(0,)]
    for l in p.stdout:
        l=l.decode('utf8','replace')
        if 'Done (' in l:
            for x,z in points:
                for b in BIOMES:p.stdin.write(f'say point {x}\nexecute positioned {x} 64 {z} run {b}\n'.encode())
            p.stdin.write(b'stop\n'); p.stdin.flush()
        m=re.search(r'point (\d+)',l)
        if m:at=int(m[1])
        m=re.search(r'\((-?\d+) blocks away',l)
        if m:found.append((at,int(m[1])))
    near={}
    for x,n in found:near[x]=min(near.get(x,99999),n)
    line=f'seed {seed} nearest ocean from each point {sorted(near.items())}'; print(line,flush=True)
    with (out/'seeds.txt').open('a') as f:f.write(line+'\n')
