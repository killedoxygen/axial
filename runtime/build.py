"""Rebuild the embedded Java runtime. Requires JDK 21 and the upstream ASM jars."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile

root = Path(__file__).resolve().parent
asm, tree = map(Path, sys.argv[1:3])
dependencies = {
    asm: ('asm', '6f3828a215c920059a5efa2fb55c233d6c54ec5cadca99ce1b1bdd10077c7ddd'),
    tree: ('asm-tree', '0f3555096b720b820bbacab0b515589bee0200bee099bda14c561738ae837ba1'),
}

files = {
    'axial/releases.tsv': (root / 'releases.tsv').read_bytes(),
    'META-INF/MANIFEST.MF': b'Manifest-Version: 1.0\r\nPremain-Class: axial.Bridge\r\n\r\n',
    'META-INF/ASM-LICENSE.txt': (root / 'ASM-LICENSE.txt').read_bytes(),
}
for path, (artifact, digest) in dependencies.items():
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        sys.exit(f'Expected org.ow2.asm:{artifact}:9.9.1')
    with zipfile.ZipFile(path) as jar:
        for name in jar.namelist():
            if name.startswith('org/') and name.endswith('.class'):
                files[name] = jar.read(name)

with tempfile.TemporaryDirectory() as temp:
    subprocess.run(['javac', '--release', '8', '-Xlint:-options', '-proc:none', '-g:none', '-cp',
                    os.pathsep.join(map(str, dependencies)),
                    '-d', temp, *sorted((root / 'src').glob('*.java'))], check=True)
    for path in Path(temp).rglob('*.class'):
        files[path.relative_to(temp).as_posix()] = path.read_bytes()
    with zipfile.ZipFile(Path(temp) / 'bridge.jar', 'w') as jar:
        for name, content in sorted(files.items()):
            # LaunchWrapper ships ASM 4. Relocate the bundled classes and their
            # constant-pool references without changing any UTF-8 entry length.
            if name.endswith('.class'):
                name = name.replace('org/objectweb/asm', 'axial/runtime/asm')
                content = content.replace(b'org/objectweb/asm', b'axial/runtime/asm')
            entry = zipfile.ZipInfo(name)
            entry.create_system = 3
            jar.writestr(entry, content)
    built = Path(temp) / 'bridge.jar'
    result = built.read_bytes()
    tests = Path(temp) / 'tests'
    subprocess.run(['javac', '--release', '8', '-Xlint:-options', '-proc:none', '-cp', built,
                    '-d', tests, root / 'test/Verify.java'], check=True)
    subprocess.run(['javac', '--release', '21', '-proc:none', '-cp', built,
                    '-d', tests, root / 'test/BridgeTest.java'], check=True)
    subprocess.run(['java', '-ea', '-Xverify:all', f'-javaagent:{built}=1.21.1',
                    '-cp', f'{tests}{os.pathsep}{built}', 'axial.BridgeTest'], check=True)

output = root / 'bridge.jar'
if '--check' in sys.argv:
    if output.read_bytes() != result:
        sys.exit('Rebuild runtime/bridge.jar')
else:
    output.write_bytes(result)
