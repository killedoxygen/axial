"""Holds memory of this Windows machine, locked, so that the rest of it has as much as a smaller computer. It ends with its input."""
import ctypes as c,sys
from ctypes import wintypes as w
k=c.WinDLL('kernel32',use_last_error=True)
class Whole(c.Structure):_fields_=[('n',w.DWORD),('load',w.DWORD)]+[(x,c.c_ulonglong) for x in('total','free','commit_limit','commit_free','v','vf','e')]
class Privilege(c.Structure):_fields_=[('n',w.DWORD),('low',w.DWORD),('high',w.LONG),('state',w.DWORD)]
def whole():
    m=Whole(); m.n=c.sizeof(m); k.GlobalMemoryStatusEx(c.byref(m)); return m
def hold(MB):
    k.GetCurrentProcess.restype=w.HANDLE; adv=c.WinDLL('advapi32',use_last_error=True); token=w.HANDLE(); adv.OpenProcessToken(w.HANDLE(k.GetCurrentProcess()),0x28,c.byref(token))
    for right in('SeIncreaseWorkingSetPrivilege','SeIncreaseQuotaPrivilege','SeIncreaseBasePriorityPrivilege','SeLockMemoryPrivilege'):
        one=Privilege(1,0,0,2); adv.LookupPrivilegeValueW(None,right,c.byref(one,4)); adv.AdjustTokenPrivileges(token,False,c.byref(one),0,None,None)
    k.VirtualAlloc.restype=c.c_void_p; me=w.HANDLE(k.GetCurrentProcess()); size=MB<<20
    k.SetProcessWorkingSetSizeEx.argtypes=[w.HANDLE,c.c_size_t,c.c_size_t,w.DWORD]
    if not k.SetProcessWorkingSetSizeEx(me,size+(256<<20),size+(512<<20),1):raise c.WinError(c.get_last_error())
    for _ in range(MB>>8):
        p=k.VirtualAlloc(None,c.c_size_t(256<<20),0x3000,4); assert p,c.WinError(c.get_last_error())
        if not k.VirtualLock(c.c_void_p(p),c.c_size_t(256<<20)):raise c.WinError(c.get_last_error())
hold((whole().total>>20)-int(sys.argv[1])); m=whole()
print('held',m.total>>20,'free',m.free>>20,flush=True); sys.stdin.read()
