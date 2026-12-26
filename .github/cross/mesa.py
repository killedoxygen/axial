"""Install software GL on a disposable hosted Windows machine."""
import ctypes as c
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import tarfile
import sys
import tempfile

def extract(folder):
    for name, digest in json.loads(Path(__file__).with_name('msys.json').read_text()).items():
        package = folder / 'pkg'
        print(name, flush=True)
        sp.run(['curl', '-fsSL', '--retry', '6', '--retry-delay', '10', '--retry-all-errors', '--max-time', '90', '-o', package,
                'https://repo.msys2.org/mingw/mingw64/' + name], check=True)
        assert hashlib.sha256(package.read_bytes()).hexdigest() == digest
        if sys.version_info < (3, 14):
            package=folder/'pkg.tar'
            with package.open('wb') as out:
                sp.run(['zstd','-dc','pkg'],cwd=folder,stdout=out,check=True)
        with tarfile.open(package) as t:
            for m in t:
                if m.isfile() and m.name.startswith('mingw64/bin/') and m.name.endswith('.dll'):
                    t.extract(m, folder, filter='data')
    return folder / 'mingw64/bin'

def install(src):
    assert os.environ['RUNNER_ENVIRONMENT'] == 'github-hosted'
    assert os.environ['GITHUB_REF'] == 'refs/heads/check/gameplay'
    dest = Path(os.environ['SystemRoot']) / 'System32'
    gl = dest / 'opengl32.dll'
    for f in src.glob('*.dll'):
        if f.name != gl.name and not (dest/f.name).exists():
            shutil.copyfile(f, dest/f.name)
    sp.run(['takeown','/f',gl],check=True)
    sp.run(['icacls',gl,'/grant','*S-1-5-32-544:F'],check=True)
    gl.rename(dest/'opengl32.system-original')
    shutil.copyfile(src/gl.name, gl)
    c.WinDLL(str(gl))
    print('System OpenGL loaded')

if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp:
        install(extract(Path(tmp)))
