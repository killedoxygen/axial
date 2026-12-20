"""Rebuild the embedded Java runtime. Requires JDK 21 and the upstream ASM jars."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import zipfile

root = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('asm', type=Path)
parser.add_argument('tree', type=Path)
parser.add_argument('--clients', type=Path, help='Regenerate bindings from verified <version>.jar files')
parser.add_argument('--check', action='store_true')
args = parser.parse_args()
dependencies = {
    args.asm: ('asm', '6f3828a215c920059a5efa2fb55c233d6c54ec5cadca99ce1b1bdd10077c7ddd'),
    args.tree: ('asm-tree', '0f3555096b720b820bbacab0b515589bee0200bee099bda14c561738ae837ba1'),
}

releases = root / 'releases.tsv'
files = {
    'axial/releases.tsv': releases.read_bytes(),
    'META-INF/MANIFEST.MF': b'Manifest-Version: 1.0\r\nPremain-Class: axial.Bridge\r\n\r\n',
    'META-INF/ASM-LICENSE.txt': (root / 'ASM-LICENSE.txt').read_bytes(),
}
for path, (artifact, digest) in dependencies.items():
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise SystemExit(f'Expected org.ow2.asm:{artifact}:9.9.1')
    with zipfile.ZipFile(path) as jar:
        for name in jar.namelist():
            if name.startswith('org/') and name.endswith('.class'):
                files[name] = jar.read(name)

with tempfile.TemporaryDirectory() as temp:
    classes = Path(temp) / 'classes'
    compiler = Path(temp) / 'compiler'
    classpath = os.pathsep.join(map(str, dependencies))
    subprocess.run(['javac', '--release', '8', '-Xlint:-options', '-proc:none', '-g:none', '-cp',
                    classpath, '-d', classes, *sorted((root / 'src').glob('*.java'))], check=True)
    classpath = f'{classes}{os.pathsep}{classpath}'
    subprocess.run(['javac', '--release', '21', '-proc:none', '-cp', classpath, '-d', compiler,
                    *sorted((root / 'compiler').glob('*.java')), root / 'test/ScreensTest.java'], check=True)
    java = ['java', '-ea', '-cp', f'{compiler}{os.pathsep}{classpath}']
    subprocess.run([*java, 'axial.ScreensTest', compiler], check=True)
    generated = Path(temp) / 'releases.tsv'
    clients = [args.clients] if args.clients else []
    subprocess.run([*java, 'axial.Client', classes, releases, generated, *clients], check=True)
    if args.check and generated.read_bytes() != files['axial/releases.tsv']:
        raise SystemExit('Rebuild runtime/releases.tsv')
    files['axial/releases.tsv'] = generated.read_bytes()
    for path in classes.rglob('*.class'):
        files[path.relative_to(classes).as_posix()] = path.read_bytes()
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
    for diagnostics in ('0', '1'):
        subprocess.run(['java', '-ea', '-Xverify:all', f'-javaagent:{built}=1.21.1',
                        '-cp', f'{tests}{os.pathsep}{built}', 'axial.BridgeTest'],
                       env=dict(os.environ, AXIAL_GAMEPLAY_DIAGNOSTICS=diagnostics), check=True)

output = root / 'bridge.jar'
if args.check:
    if output.read_bytes() != result:
        raise SystemExit('Rebuild runtime/bridge.jar')
else:
    if args.clients:
        releases.write_bytes(files['axial/releases.tsv'])
    output.write_bytes(result)
