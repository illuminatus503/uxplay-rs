# calidad.py BINARY PORT DISPLAY [MBIT:SECONDS...]: what the window shows while the network makes the quality of a
# video change. DISPLAY must be a hidden X server (never the one in use). hls/ as for the loading times: master.m3u8
# and variants of 90 s in pieces of 5 s. Prints the changes of windows, black pictures and still pictures.
import sys, os, re, socket, threading, http.server, time, subprocess, plistlib, uuid, ctypes
B, P, DISPLAY = sys.argv[1], int(sys.argv[2]), sys.argv[3]
STEPS = [tuple(map(float, x.split(':'))) for x in sys.argv[4:]] or [(12, 15), (1.5, 25), (12, 25)]
SP = P - 40; MBIT = STEPS[0][0]; T0 = time.time(); gate = threading.Lock(); free = [0.0]; asked = []
now = lambda: time.time() - T0
class Server(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def do_GET(self):
        name = os.path.basename(self.path); time.sleep(.04)
        try: data = open('hls/' + name, 'rb').read()
        except OSError: self.send_error(404); return
        asked.append((now(), name)); self.send_response(200); self.send_header('Content-Length', str(len(data))); self.end_headers()
        try:
            for i in range(0, len(data), 16384):
                part = data[i:i + 16384]
                with gate: free[0] = max(free[0], time.time()) + len(part) * 8 / MBIT / 1e6; until = free[0]
                time.sleep(max(0, until - time.time())); self.wfile.write(part)
        except OSError: pass
class H(http.server.ThreadingHTTPServer): daemon_threads = True
threading.Thread(target=H(('127.0.0.1', SP), Server).serve_forever, daemon=True).start()

X = ctypes.CDLL('libX11.so.6'); W = ctypes.c_ulong; I = ctypes.c_int; U = ctypes.c_uint
X.XOpenDisplay.restype = ctypes.c_void_p; X.XDefaultRootWindow.restype = W; X.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
X.XQueryTree.argtypes = [ctypes.c_void_p, W] + [ctypes.c_void_p] * 4; X.XFree.argtypes = [ctypes.c_void_p]
X.XGetWindowAttributes.argtypes = [ctypes.c_void_p, W, ctypes.c_void_p]
HANDLER = ctypes.CFUNCTYPE(I, ctypes.c_void_p, ctypes.c_void_p); quiet = HANDLER(lambda d, e: 0); X.XSetErrorHandler(quiet)  # a window can end meanwhile
d = X.XOpenDisplay(DISPLAY.encode()); assert d, 'no display'
def windows(w, depth=0):
    r, p, c, n = W(), W(), ctypes.POINTER(W)(), U(); out = []
    if not X.XQueryTree(d, w, *map(ctypes.byref, (r, p, c, n))): return out
    for i in range(n.value):
        a = (I * 64)()
        if X.XGetWindowAttributes(d, c[i], a) and a[23] == 2 and a[2] > 1: out.append((hex(c[i]), a[0], a[1], a[2], a[3]))  # map_state: viewable
        if depth < 2: out += windows(c[i], depth + 1)
    if n.value: X.XFree(c)
    return out

out = open('log-calidad', 'w'); env = {**os.environ, 'DISPLAY': DISPLAY}; env.pop('WAYLAND_DISPLAY', None)
p = subprocess.Popen([B, '-rc', '/dev/null', '-n', 'Prueba calidad', '-nh', '-m', '02:00:00:00:73:89', '-p', str(P), '-vs', 'xvimagesink', '-fs', '-as', 'fakesink sync=true', '-vsync', 'no', '-hls', '-d'], stdout=out, stderr=out, env=env); time.sleep(1.5)
S = {'X-Apple-Session-ID': str(uuid.uuid4())}
def con(): return socket.create_connection(('127.0.0.1', P + 1), 5)
def req(c, m, u, b=b'', h={}):
    c.sendall((f'{m} {u} HTTP/1.1\r\n' + ''.join(f'{k}: {x}\r\n' for k, x in {**S, **h, 'Content-Length': len(b)}.items()) + '\r\n').encode() + b); r = b''
    while b'\r\n\r\n' not in r:
        x = c.recv(65536)
        if not x: return b''
        r += x
    q, r = r.split(b'\r\n\r\n', 1); n = re.search(rb'(?i)content-length: *(\d+)', q); n = int(n[1]) if n else 0
    while len(r) < n: r += c.recv(65536)
    return r
L, A = 160, 90; grab = None; frames = []; going = True
def pictures():
    while going and (x := grab.stdout.read(L * A)): frames.append((now(), x)) if len(x) == L * A else None
def watch():
    last = None
    while going:
        x = windows(X.XDefaultRootWindow(d))
        if x != last: print(f'{now():6.1f} s windows {x}', flush=True); last = x
        time.sleep(.02)
try:
    e = con(); req(e, 'POST', '/reverse', h={'Upgrade': 'PTTH/1.0', 'Connection': 'Upgrade', 'X-Apple-Purpose': 'event'}); c = con()
    grab = subprocess.Popen(['ffmpeg', '-v', 'error', '-f', 'x11grab', '-draw_mouse', '0', '-framerate', '15', '-i', DISPLAY, '-vf', f'scale={L}:{A}:flags=neighbor,format=gray', '-f', 'rawvideo', '-'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    threads = [threading.Thread(target=f, daemon=True) for f in (pictures, watch)]; [t.start() for t in threads]
    req(c, 'POST', '/play', plistlib.dumps({'uuid': 'v', 'Content-Location': f'http://127.0.0.1:{SP}/master.m3u8', 'Start-Position-Seconds': 0.0}, fmt=plistlib.FMT_BINARY), {'Content-Type': 'application/x-apple-binary-plist'})
    n = 0
    for MBIT, seconds in STEPS:
        print(f'{now():6.1f} s network {MBIT} Mbit/s', flush=True); time.sleep(seconds); n += 1
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-f', 'x11grab', '-draw_mouse', '0', '-i', DISPLAY, '-frames:v', '1', f'calidad-{n}.png'])
    going = False; time.sleep(.3)
    last = ''
    for t, name in asked:
        v = name.split('_')[0]
        if name.endswith('.ts') and v != last: print(f'{t:6.1f} s downloads {name}'); last = v
    light = [(t, sum(x) / len(x), x) for t, x in frames]; first = next((i for i, x in enumerate(light) if x[1] > 30), None); print('pictures', len(light), 'first', first is not None and f'{light[first][0]:.1f} s')
    if first is not None:
        seen = light[first:]; print('black', [f'{t:.2f}' for t, m, _ in seen if m < 20][:20]); still = seen[0][0]
        for (t0, _, a), (t, _, b) in zip(seen, seen[1:]):
            if a != b:
                if t - still > .25: print(f'  still for {t - still:.2f} s at {still:.1f} s')
                still = t
        gap = max(b[0] - a[0] for a, b in zip(seen, seen[1:])); print(f'end; longest time without looking {gap:.2f} s; program alive {p.poll() is None}')
finally:
    going = False
    if grab: grab.terminate()
    p.terminate(); p.wait(8)
