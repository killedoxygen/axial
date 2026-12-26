"""Asks a program to end the way Windows does at logout: through the Restart Manager, without force."""
import ctypes as c, sys, time
from ctypes import wintypes as w
rm, k = c.windll.rstrtmgr, c.windll.kernel32
class FT(c.Structure): _fields_ = [('lo', w.DWORD), ('hi', w.DWORD)]
class UP(c.Structure): _fields_ = [('pid', w.DWORD), ('start', FT)]
k.OpenProcess.restype = w.HANDLE
s, key = w.DWORD(), c.create_unicode_buffer(33)
print('start', rm.RmStartSession(c.byref(s), 0, key), end=' ')
ps = (UP * len(sys.argv[1:]))()
for i, p in enumerate(sys.argv[1:]):
    h = k.OpenProcess(0x1000, False, int(p)); a, b, d, e = FT(), FT(), FT(), FT(); k.GetProcessTimes(w.HANDLE(h), c.byref(a), c.byref(b), c.byref(d), c.byref(e)); ps[i].pid = int(p); ps[i].start = a
print('register', rm.RmRegisterResources(s, 0, None, len(ps), ps, 0, None), end=' '); t = time.time()
print('shutdown', rm.RmShutdown(s, int('force' in sys.argv), None), f'{time.time() - t:.1f} s (0 = it ended, 351 = it refused or did not answer)')
class PI(c.Structure): _fields_ = [('p', UP), ('name', c.c_wchar * 256), ('service', c.c_wchar * 64), ('type', w.DWORD), ('status', w.DWORD), ('ts', w.DWORD), ('restartable', w.BOOL)]
need, have, why, all_ = w.UINT(), w.UINT(20), w.DWORD(), (PI * 20)(); rm.RmGetList(s, c.byref(need), c.byref(have), all_, c.byref(why))
print('afterwards', [(x.p.pid, x.name, f'type {x.type}', f'status {x.status:#x}') for x in all_[:have.value]], 'reasons', why.value, '(1 runs, 2 stopped, 0x10 error on stop)'); rm.RmEndSession(s)
