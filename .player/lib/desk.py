"""The desktop itself: pictures of the screen, mouse, keys and windows. desk.py shot out.png | windows | click x y | key Return | type text"""
import os, subprocess as sp, sys, time, ctypes as c
win = os.name == 'nt'
if win:
    from ctypes import wintypes as w
    u, k = c.windll.user32, c.windll.kernel32
    u.SetProcessDPIAware()
    u.GetForegroundWindow.restype = w.HWND
    class MI(c.Structure): _fields_ = [('dx', w.LONG), ('dy', w.LONG), ('data', w.DWORD), ('flags', w.DWORD), ('time', w.DWORD), ('extra', c.c_void_p)]
    class KI(c.Structure): _fields_ = [('vk', w.WORD), ('scan', w.WORD), ('flags', w.DWORD), ('time', w.DWORD), ('extra', c.c_void_p)]
    class U(c.Union): _fields_ = [('mi', MI), ('ki', KI)]
    class IN(c.Structure): _anonymous_ = ('u',); _fields_ = [('type', w.DWORD), ('u', U)]
    VK = dict(Return=13, Escape=27, Tab=9, space=32, w=0x57, a=0x41, s=0x53, d=0x44, e=0x45, t=0x54, F1=0x70, F2=0x71, F3=0x72, F4=0x73, Alt_L=0x12, Control_L=0x11, Shift_L=0x10, BackSpace=8, Up=38, Down=40, Left=37, Right=39, Delete=46, Home=36)
    def send(i): return u.SendInput(1, c.byref(i), c.sizeof(IN))
    def press(vk, up): i = IN(type=1); i.ki = KI(vk, u.MapVirtualKeyW(vk, 0), (2 if up else 0) | (1 if vk in (37, 38, 39, 40, 46, 36) else 0), 0, None); return send(i)
def shot(path):
    if win:
        sp.run(['powershell', '-NoProfile', '-Command', f"Add-Type -AssemblyName System.Windows.Forms,System.Drawing;$b=[Windows.Forms.SystemInformation]::VirtualScreen;$i=New-Object Drawing.Bitmap $b.Width,$b.Height;$g=[Drawing.Graphics]::FromImage($i);$g.CopyFromScreen($b.Left,$b.Top,0,0,$i.Size);$i.Save('{path}')"], check=True)
    else: sp.run(['import', '-window', 'root', path], check=True)
def windows():
    if not win:
        print(sp.run("for i in $(xdotool search --onlyvisible --name '.' 2>/dev/null); do echo \"$i $(xdotool getwindowpid $i 2>/dev/null) $(xdotool getwindowgeometry --shell $i | tr '\\n' ' ') $(xdotool getwindowname $i)\"; done", shell=True, capture_output=True, text=True).stdout); return
    @c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def visit(h, _):
        if u.IsWindowVisible(w.HWND(h)):
            t = c.create_unicode_buffer(200); u.GetWindowTextW(w.HWND(h), t, 200); r = w.RECT(); u.GetWindowRect(w.HWND(h), c.byref(r)); p = w.DWORD(); u.GetWindowThreadProcessId(w.HWND(h), c.byref(p))
            cl = c.create_unicode_buffer(100); u.GetClassNameW(w.HWND(h), cl, 100)
            if r.right - r.left > 1: print(h, p.value, (r.left, r.top, r.right, r.bottom), cl.value, '|', t.value)
        return True
    u.EnumWindows(visit, 0)
def move(x, y):
    if win: u.SetCursorPos(x, y)
    else: sp.run(['xdotool', 'mousemove', str(x), str(y)])
def button(up, right=False):
    if win: i = IN(type=0); i.mi = MI(0, 0, 0, (16 if up else 8) if right else (4 if up else 2), 0, None); send(i)
    else: sp.run(['xdotool', 'mouseup' if up else 'mousedown', '3' if right else '1'])
def look(dx, dy):
    if win: i = IN(type=0); i.mi = MI(dx, dy, 0, 1, 0, None); send(i)
    else: sp.run(['xdotool', 'mousemove_relative', '--', str(dx), str(dy)])
def click(x, y, right=False): move(x, y); time.sleep(.15); button(False, right); time.sleep(.08); button(True, right); time.sleep(.1)
def key(name, hold=.06):
    if win: press(VK[name], False); time.sleep(hold); press(VK[name], True)
    else: sp.run(['xdotool', 'keydown', name]); time.sleep(hold); sp.run(['xdotool', 'keyup', name])
def write(text):
    if win:
        for ch in text:
            for up in (0, 2): i = IN(type=1); i.ki = KI(0, ord(ch), 4 | up, 0, None); send(i)
            time.sleep(.01)
    else: sp.run(['xdotool', 'type', '--delay', '30', text])
def focus(title):
    if win:
        h = u.FindWindowW(None, title); 
        if h: press(0xE8, False); press(0xE8, True); u.ShowWindow(w.HWND(h), 9); u.SetForegroundWindow(w.HWND(h))
        return h
    return sp.run(['xdotool', 'search', '--onlyvisible', '--name', title, 'windowactivate', '--sync'], capture_output=True).returncode == 0
def drag(x1, y1, x2, y2, shots=None):
    move(x1, y1); time.sleep(.3); button(False); time.sleep(.3)
    for n in range(1, 31): move(int(x1 + (x2 - x1) * n / 30), int(y1 + (y2 - y1) * n / 30)); time.sleep(.04)
    for n in range(8): move(x2 + n % 3, y2 + n % 2); time.sleep(.1)
    if shots: shot(shots)
    button(True); time.sleep(.3)
def place(handle, x, y, wide, high):
    if win: u.ShowWindow(w.HWND(handle), 9); u.MoveWindow(w.HWND(handle), x, y, wide, high, True); u.SetForegroundWindow(w.HWND(handle))
    else: sp.run(['xdotool', 'windowactivate', str(handle), 'windowmove', str(handle), str(x), str(y), 'windowsize', str(handle), str(wide), str(high)])
def front(handle):
    if win: press(0xE8, False); press(0xE8, True); u.ShowWindow(w.HWND(handle), 9); u.SetForegroundWindow(w.HWND(handle))
    else: sp.run(['xdotool', 'windowactivate', str(handle)])
if __name__ == '__main__':
    a = sys.argv[1:]
    dict(shot=lambda: shot(a[1]), windows=windows, click=lambda: click(int(a[1]), int(a[2])), key=lambda: [key(x) or time.sleep(.1) for x in a[1:]], type=lambda: write(a[1]), dig=lambda: (button(False), time.sleep(float(a[1])), button(True)), look=lambda: look(int(a[1]), int(a[2])), hold=lambda: key(a[1], float(a[2])), focus=lambda: print(focus(a[1])), drag=lambda: drag(*map(int, a[1:5]), *a[5:6]), front=lambda: front(int(a[1])), place=lambda: place(*map(int, a[1:6])))[a[0]]()
