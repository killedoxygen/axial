"""What Windows does with each thread of the game: it runs, it is ready and gets no processor, or it waits. Java calls the first two the same."""
import ctypes as c, gzip, json, struct, threading, time

ENTRY=struct.Struct('<qqqI4xQQQiiIII4x')   # kernel, user, created, waited, start, process, thread, priority, base, switches, state, reason
def rows(buffer,size,pid,mine=0):
    """The threads of the game, and how many threads of others run at this moment. The idle process and the recorder do not count."""
    at=0; found=[]; others=0
    while at+256<=size:
        ahead,count=struct.unpack_from('<II',buffer,at); owner=struct.unpack_from('<Q',buffer,at+80)[0]
        if owner==pid:found=[ENTRY.unpack_from(buffer,at+256+80*n) for n in range(count)]
        elif owner not in(0,mine):others+=sum(struct.unpack_from('<I',buffer,at+256+80*n+68)[0]==2 for n in range(count))
        if not ahead:break
        at+=ahead
    return found,others

def dump(pid,file,turn):
    """The native stacks, start addresses and processor times of all threads and the loaded and unloaded libraries, without the rest of the memory. Half a second between two of them."""
    if turn:time.sleep(.5)
    k=c.WinDLL('kernel32',use_last_error=True); d=c.WinDLL('dbghelp',use_last_error=True)
    k.OpenProcess.restype=c.c_void_p; k.CreateFileW.restype=c.c_void_p; k.CreateFileW.argtypes=[c.c_wchar_p,c.c_ulong,c.c_ulong,c.c_void_p,c.c_ulong,c.c_ulong,c.c_void_p]; k.CloseHandle.argtypes=[c.c_void_p]
    d.MiniDumpWriteDump.argtypes=[c.c_void_p,c.c_ulong,c.c_void_p,c.c_ulong,c.c_void_p,c.c_void_p,c.c_void_p]
    began=time.perf_counter(); process=k.OpenProcess(0x1FFFFF,False,pid); to=k.CreateFileW(str(file),0x40000000,0,None,2,0x80,None)
    try:
        # Thread information and unloaded libraries.
        done=d.MiniDumpWriteDump(process,pid,to,0x1000|0x20,None,None,None); error=c.get_last_error()
    finally:k.CloseHandle(to); k.CloseHandle(process)
    return [bool(done),error,file.stat().st_size,round(1000*(time.perf_counter()-began))]

class Turns(threading.Thread):
    """Looks about 200 times a second from the click on, seldom before it, and ends with the flight."""
    def __init__(self,process,marks,file):
        super().__init__(daemon=True); self.process=process; self.marks=marks; self.file=file; self.error=None
        self.k=c.WinDLL('kernel32',use_last_error=True); self.nt=c.WinDLL('ntdll')
        self.k.GetCurrentThread.restype=c.c_void_p; self.k.SetThreadAffinityMask.argtypes=[c.c_void_p,c.c_size_t]; self.k.SetThreadAffinityMask.restype=c.c_size_t
        self.k.OpenThread.restype=c.c_void_p; self.k.OpenThread.argtypes=[c.c_ulong,c.c_int,c.c_ulong]; self.k.CloseHandle.argtypes=[c.c_void_p]; self.k.LocalFree.argtypes=[c.c_void_p]
        self.k.GetThreadDescription.argtypes=[c.c_void_p,c.POINTER(c.c_void_p)]; self.k.GetThreadDescription.restype=c.c_long; self.k.GetThreadIdealProcessorEx.argtypes=[c.c_void_p,c.c_void_p]
        self.nt.NtQuerySystemInformation.argtypes=[c.c_ulong,c.c_void_p,c.c_ulong,c.POINTER(c.c_ulong)]; self.nt.NtQuerySystemInformation.restype=c.c_long
    def about(self,thread):
        """Its name and the processor that Windows prefers for it."""
        h=self.k.OpenThread(0x800,0,thread)
        if not h:return None
        try:
            text=c.c_void_p(); name=''
            if self.k.GetThreadDescription(h,c.byref(text))>=0 and text.value:name=c.wstring_at(text.value); self.k.LocalFree(text)
            ideal=(c.c_ubyte*4)(); return name,ideal[2] if self.k.GetThreadIdealProcessorEx(h,ideal) else None
        finally:self.k.CloseHandle(h)
    def run(self):
        try:self.look()
        except Exception as e:self.error=repr(e)
    def look(self):
        import os
        # The game has the processors 0 and 2.
        placed=self.k.SetThreadAffinityMask(self.k.GetCurrentThread(),10); size=c.c_ulong(); buffer=c.create_string_buffer(8<<20); began=time.perf_counter()
        at=[]; others=[]; seen={}; used=[]; known=lambda word:any(m[1].startswith(word) for m in list(self.marks))
        while self.process.poll() is None and not known('travel'):
            if not known('title'):time.sleep(.25); continue
            fast=known('open'); status=self.nt.NtQuerySystemInformation(5,buffer,len(buffer),c.byref(size))
            if status:raise OSError(hex(status&0xffffffff))
            found,more=rows(buffer,size.value,self.process.pid,os.getpid()); n=len(at); at.append(round(1000*(time.perf_counter()-began),1)); others.append(more)
            for kernel,user,_,_,_,_,thread,priority,base,switches,state,reason in found:
                t=seen.setdefault(thread,dict(first=n,names=[],ideal=[],base=[],state=bytearray(),reason=bytearray(),priority=bytearray()))
                t['state'].append(48+state); t['reason'].append(48+reason); t['priority'].append(48+priority)
                if not t['base'] or t['base'][-1][1]!=base:t['base'].append([n,base])
            # Names change after a start, and so can the processor.
            if n%(60 if fast else 20)==0:
                used.append([n,{r[6]:[(r[0]+r[1])//10000,r[9]] for r in found}])
                for r in found:
                    a=self.about(r[6])
                    if a:
                        t=seen[r[6]]
                        if a[0] and a[0] not in t['names']:t['names'].append(a[0])
                        if a[1] is not None and (not t['ideal'] or t['ideal'][-1][1]!=a[1]):t['ideal'].append([n,a[1]])
            time.sleep(.004 if fast else .1)
        for t in seen.values():
            for key in('state','reason','priority'):t[key]=t[key].decode('latin1')
        with gzip.open(self.file,'wt',encoding='utf8') as f:json.dump(dict(placed=placed,marks=list(self.marks),at=at,others=others,used=used,threads=seen),f)
