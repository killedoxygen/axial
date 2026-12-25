"""Gets the names of the functions in the Java of a game."""
from pathlib import Path
import os, sys, urllib.request, zipfile
lab=Path(os.environ['RUNNER_TEMP']).resolve()/'Lab'; lab.mkdir(exist_ok=True); symbols=lab/'symbols'; symbols.mkdir(exist_ok=True)
release='17.0.21.1' if '1.18.2' in os.environ['GAME'] else '21.0.13.1'
data=urllib.request.urlopen(f'https://aka.ms/download-jdk/microsoft-jdk-debugsymbols-{release}-windows-x64.zip',timeout=180).read(); z=lab/'symbols.zip'; z.write_bytes(data)
with zipfile.ZipFile(z) as f:
    for n in f.namelist():
        if n.endswith('.pdb'):(symbols/Path(n).name).write_bytes(f.read(n)); (symbols/Path(n).name.replace('.dll.pdb','.pdb')).write_bytes(f.read(n))
print(sorted(p.name for p in symbols.iterdir())[:80])
