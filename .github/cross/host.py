import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import re
import signal
import subprocess as sp
import sys
import time

win = os.name == 'nt'
if win:
    k, u, ps = c.windll.kernel32, c.windll.user32, c.windll.psapi
    u.SetProcessDPIAware()
    k.OpenProcess.restype = w.HANDLE
    u.GetForegroundWindow.restype = w.HWND

def inventory():
    if win:
        data = sp.check_output(['tasklist','/FO','CSV','/NH']).decode(errors='replace')
        return sorted(int(x) for x in re.findall(r'(?im)^"javaw?\.exe","(\d+)"',data))
    return sorted(int(p.name) for p in Path('/proc').glob('[0-9]*') if java(p))

def java(p):
    try:
        return (p/'comm').read_text().strip() == 'java'
    except OSError:
        return False

def interrupt(proc):
    if win:
        proc.stdin.write(b'Q')
        proc.stdin.flush()
    else:
        proc.send_signal(signal.SIGINT)

def inspect(pid):
    if win:
        h=w.HANDLE(k.OpenProcess(0x410,0,pid))
        assert h
        try:
            buf=c.create_unicode_buffer(32768)
            size=w.DWORD(len(buf))
            assert k.QueryFullProcessImageNameW(h,0,buf,c.byref(size))
            exe=Path(buf.value)
            if exe.name.lower()=='javaw.exe':exe=exe.with_name('java.exe')
            class Region(c.Structure):
                _fields_=[('base',c.c_void_p),('alloc',c.c_void_p),('prot',w.DWORD),('n',c.c_size_t),
                          ('state',w.DWORD),('protect',w.DWORD),('kind',w.DWORD)]
            region=Region()
            names=set()
            addr=0
            while k.VirtualQueryEx(h,c.c_void_p(addr),c.byref(region),c.sizeof(region)):
                if region.kind in (0x40000,0x1000000) and region.state==0x1000:
                    if ps.GetMappedFileNameW(h,c.c_void_p(addr),buf,len(buf)):
                        names.add(Path(buf.value).name)
                if region.n==0: break
                addr=(region.base or 0)+region.n
        finally:
            k.CloseHandle(h)
    else:
        proc=Path('/proc')/str(pid)
        exe=(proc/'exe').resolve(strict=True)
        names={line.split('/')[-1] for line in (proc/'maps').read_text().splitlines() if '/' in line}
    vm=exe.parent.parent
    release=vm/'release'
    versions=[line for line in release.read_text(errors='replace').splitlines() if re.match('^(JAVA_VERSION|IMPLEMENTOR|IMPLEMENTOR_VERSION)=',line)] if release.is_file() else []
    return dict(executable=str(exe),component=vm.name, version=versions,
                mapped=sorted(n for n in names if n.lower().endswith(('.jsa','.tab','gallium_wgl.dll','opengl32.dll','swrast_dri.so'))))

def stacks(pid,path):
    """What each thread of a game does that doesn't get on: twice, so that a wait shows as one."""
    tool=next(Path(os.environ[n])/'bin'/('jstack.exe' if win else 'jstack') for n in('JAVA_HOME_21_X64','JAVA_HOME_17_X64') if n in os.environ); said=[]
    for turn in range(2):
        if turn:time.sleep(6)
        try:r=sp.run([str(tool),'-l',str(pid)],capture_output=True,timeout=60); said.append((r.stdout or r.stderr).decode(errors='replace'))
        except (OSError,sp.TimeoutExpired) as e:said.append(repr(e))
    Path(path).write_text('\n\n==== 6 seconds later ====\n\n'.join(said),encoding='utf8')
    # The threads that wait for each other or for a lock, without the many that are idle.
    rows=[]; name=''
    for l in said[-1].splitlines():
        if l.startswith('"'):name=l.split('"')[1]
        if name in('Render thread','main','Server thread') and l.startswith('\tat ') or 'deadlock' in l.lower() or 'waiting to lock' in l:rows.append(f'{name}: {l.strip()}'[:200])
    return rows[:40]

def window(pid):
    found=[]
    @c.WINFUNCTYPE(w.BOOL,w.HWND,w.LPARAM)
    def visit(hwnd,_):
        p=w.DWORD()
        u.GetWindowThreadProcessId(w.HWND(hwnd),c.byref(p))
        if p.value==pid and u.IsWindowVisible(w.HWND(hwnd)):
            box=w.RECT()
            u.GetClientRect(w.HWND(hwnd),c.byref(box))
            found.append((box.right*box.bottom,hwnd,box.right,box.bottom))
        return True
    u.EnumWindows(visit,0)
    return max(found,default=(0,0,0,0))[1:]

def asked(pid,out,label,emit,own=False):
    """A window of another process of a game that waits for the player, such as the update question of Essential. It is recorded and closed without an answer."""
    if not win:return 0
    look=lambda s:sp.run(['powershell','-NoProfile','-NonInteractive','-Command','[Console]::OutputEncoding=[Text.Encoding]::UTF8;'+s],capture_output=True,timeout=60).stdout.decode('utf8','replace').strip()
    which=f'ParentProcessId={pid}'+(f' or ProcessId={pid}' if own else '')
    try:rows=[r for r in json.loads(look(f'ConvertTo-Json -Compress @(Get-CimInstance Win32_Process -Filter "{which}" | ForEach-Object {{ $p=Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue; @{{pid=$_.ProcessId;name=$_.Name;title=$p.MainWindowTitle;window=[int64]$p.MainWindowHandle}} }})') or '[]') if r['window']]
    except (ValueError,OSError,sp.TimeoutExpired):return 0
    for r in rows:
        n=len(list(Path(out).glob(f'{label}.asked*.png')))
        try:shot(r['pid'],Path(out)/f'{label}.asked{n}.png')
        except Exception:pass
        emit('asked',label=label,name=r['name'],title=r['title'],closed=look(f"(Get-Process -Id {r['pid']}).CloseMainWindow()"))
    return len(rows)

def shot(pid,path):
    if win:
        hwnd,W,H=window(pid)
        if not hwnd: return 'no visible window'
        script=r'''
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public class Capture {
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rc);
[StructLayout(LayoutKind.Sequential)] public struct RECT { public int left,top,right,bottom; }
}'
$rc = New-Object Capture+RECT
[Capture]::GetWindowRect([IntPtr]HWNDVALUE,[ref]$rc) | Out-Null
$b = New-Object Drawing.Bitmap ($rc.right-$rc.left),($rc.bottom-$rc.top)
$g = [Drawing.Graphics]::FromImage($b)
$d=$g.GetHdc()
[Capture]::PrintWindow([IntPtr]HWNDVALUE,$d,2) | Out-Null
$g.ReleaseHdc($d)
$b.Save('FILEVALUE',[Drawing.Imaging.ImageFormat]::Png)
try {
$g.CopyFromScreen($rc.left,$rc.top,0,0,$b.Size)
$b.Save('REALVALUE',[Drawing.Imaging.ImageFormat]::Png)
} catch {}
$g.Dispose()
$b.Dispose()
'''
        sp.run(['powershell','-NoProfile','-NonInteractive','-Command',script.replace('HWNDVALUE',str(hwnd)).replace('FILEVALUE',str(path)).replace('REALVALUE',str(path.with_suffix('.screen.png')))],check=True,timeout=12)
        return [W,H]
    sp.run(['import','-window','root',str(path)],check=True,timeout=10)
    return 'root'

if __name__=='__main__' and sys.argv[1]=='console':
    # The runner can pass down the ignore-Ctrl+C attribute. Reset it before spawn.
    assert k.SetConsoleCtrlHandler(None,False)
    app=sp.Popen([sys.argv[2]],stdin=sp.DEVNULL,stdout=sys.stdout,stderr=sys.stdout)
    assert k.SetConsoleCtrlHandler(None,True)
    if sys.stdin.buffer.read(1)==b'Q' and app.poll() is None:
        assert k.GenerateConsoleCtrlEvent(0,0)
    try:sys.exit(app.wait(36))
    except sp.TimeoutExpired:
        print('WARN console timeout',flush=True)
        app.kill()
        sys.exit(app.wait())
