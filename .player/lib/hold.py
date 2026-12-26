"""hold.py wait: stops the next game process the moment it appears and prints its number.  hold.py go <pid>: lets it run."""
import os, signal, subprocess as sp, sys, time
win = os.name == 'nt'
if win:
    import ctypes as c
    from ctypes import wintypes as w
    k, nt = c.windll.kernel32, c.windll.ntdll
    class PE(c.Structure): _fields_ = [('size', w.DWORD), ('usage', w.DWORD), ('pid', w.DWORD), ('heap', c.c_size_t), ('mod', w.DWORD), ('threads', w.DWORD), ('parent', w.DWORD), ('pri', c.c_long), ('flags', w.DWORD), ('exe', c.c_wchar * 260)]
    k.CreateToolhelp32Snapshot.restype = w.HANDLE; k.OpenProcess.restype = w.HANDLE
    def javas():
        s = w.HANDLE(k.CreateToolhelp32Snapshot(2, 0)); p = PE(); p.size = c.sizeof(PE); out = []; ok = k.Process32FirstW(s, c.byref(p))
        while ok:
            if p.exe.lower() in ('java.exe', 'javaw.exe'): out.append(p.pid)
            ok = k.Process32NextW(s, c.byref(p))
        k.CloseHandle(s); return out
    def move(pid, name): h = w.HANDLE(k.OpenProcess(0x0800, False, pid)); getattr(nt, name)(h); k.CloseHandle(h)
    stop, go = (lambda p: move(p, 'NtSuspendProcess')), (lambda p: move(p, 'NtResumeProcess'))
    game = lambda p: '--gameDir' in sp.run(['powershell', '-NoProfile', '-Command', f'(Get-CimInstance Win32_Process -Filter "ProcessId={p}").CommandLine'], capture_output=True, text=True, errors='replace').stdout
else:
    def javas():
        out = []
        for p in os.listdir('/proc'):
            if p.isdigit():
                try:
                    if open(f'/proc/{p}/comm').read().strip() == 'java': out.append(int(p))
                except OSError: pass
        return out
    stop, go = (lambda p: os.kill(p, signal.SIGSTOP)), (lambda p: os.kill(p, signal.SIGCONT))
    def game(p):
        try: return b'--gameDir' in open(f'/proc/{p}/cmdline', 'rb').read()
        except OSError: return False
if sys.argv[1] == 'go': go(int(sys.argv[2])); sys.exit()
known, t = set(javas()), time.time()
while time.time() - t < 300:
    for p in javas():
        if p in known: continue
        known.add(p); stop(p)
        if game(p): print(p, flush=True); sys.exit()
        go(p)
    time.sleep(.01)
