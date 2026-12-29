"""Which program has the window in front. Windows raises the threads of that one, so a game behind another window gets less of a full processor."""
import ctypes as c, json, os, subprocess as sp, sys, threading, time
from ctypes import wintypes as w

def owner():
    """The process of the window in front, its program and its title. No window at all happens for moments."""
    u,k=c.WinDLL('user32'),c.WinDLL('kernel32'); u.GetForegroundWindow.restype=c.c_void_p; u.GetWindowThreadProcessId.argtypes=[c.c_void_p,c.POINTER(w.DWORD)]; u.GetWindowTextW.argtypes=[c.c_void_p,c.c_wchar_p,c.c_int]
    window=u.GetForegroundWindow()
    if not window:return 0,'nothing',''
    pid=w.DWORD(); u.GetWindowThreadProcessId(window,c.byref(pid)); title=c.create_unicode_buffer(120); u.GetWindowTextW(window,title,120)
    k.OpenProcess.restype=c.c_void_p; k.OpenProcess.argtypes=[w.DWORD,w.BOOL,w.DWORD]; k.CloseHandle.argtypes=[c.c_void_p]; k.QueryFullProcessImageNameW.argtypes=[c.c_void_p,w.DWORD,c.c_wchar_p,c.POINTER(w.DWORD)]
    h=k.OpenProcess(0x1000,0,pid.value); name='?'
    if h:
        text=c.create_unicode_buffer(600); size=w.DWORD(600)
        if k.QueryFullProcessImageNameW(h,0,text,c.byref(size)):name=os.path.basename(text.value)
        k.CloseHandle(h)
    return pid.value,name,title.value

class Front(threading.Thread):
    """Every change of it during a play."""
    def __init__(self,process,now):super().__init__(daemon=True); self.process=process; self.now=now; self.rows=[]
    def run(self):
        last=None
        while self.process.poll() is None:
            pid,name,title=owner(); who='game' if pid==self.process.pid else name
            if (who,title)!=last:last=who,title; self.rows.append([self.now(),who,title[:60]])
            time.sleep(.1)

COVER='''
import ctypes as c, tkinter
window=tkinter.Tk(); window.title("Another window"); window.geometry("220x80+0+0"); window.update()
u,k=c.WinDLL("user32"),c.WinDLL("kernel32"); u.GetForegroundWindow.restype=u.GetAncestor.restype=c.c_void_p
u.GetAncestor.argtypes=[c.c_void_p,c.c_uint]; u.GetWindowThreadProcessId.argtypes=[c.c_void_p,c.c_void_p]; u.BringWindowToTop.argtypes=u.SetForegroundWindow.argtypes=[c.c_void_p]
mine=u.GetAncestor(window.winfo_id(),2)
def front():
    # Only who takes part in the input of the window in front may put another one there.
    thread=u.GetWindowThreadProcessId(u.GetForegroundWindow(),None); own=k.GetCurrentThreadId()
    u.AttachThreadInput(own,thread,1); u.BringWindowToTop(mine); u.SetForegroundWindow(mine); u.AttachThreadInput(own,thread,0)
window.after(200,front); window.mainloop()
'''
def cover():
    """A small window of another program in front of the game, as when the player reads something else."""
    return sp.Popen([sys.executable,'-c',COVER],stdin=sp.DEVNULL)

def below(rows,pid):
    """All that a process started, and what that started."""
    found=[pid]
    for parent in found:found+=[r['ProcessId'] for r in rows if r['ParentProcessId']==parent and r['ProcessId'] not in found]
    return found[1:]
def started(pid):
    text=sp.run(['powershell','-NoProfile','-NonInteractive','-Command','ConvertTo-Json -Compress @(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name)'],capture_output=True,timeout=60).stdout.decode(errors='replace')
    rows=json.loads(text or '[]'); kids=below(rows,pid); return {r['ProcessId']:r['Name'] for r in rows if r['ProcessId'] in kids}
def end(programs):
    """A mod's own program outlives the game and later puts its window in front of the next one."""
    for pid in programs:sp.run(['taskkill','/F','/T','/PID',str(pid)],capture_output=True)
