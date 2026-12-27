# carga.py BINARY PORT MBIT RTT_MS [start]: how long a video needs to move after /play and after a seek, through a
# limited network. hls/ holds master.m3u8 and its variants, 90 s long. SINK chooses the video sink.
import sys, os, socket, threading, http.server, time, subprocess, plistlib, uuid, re, collections
B, P, MBIT, RTT = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), float(sys.argv[4]) / 1000
START = float(sys.argv[5]) if len(sys.argv) > 5 else 0.0
SP = P - 40; T0 = time.time(); log = []; gate = threading.Lock(); free = [0.0]
class Server(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def setup(self): super().setup(); time.sleep(3 * RTT)  # TCP and TLS
    def do_GET(self):
        name = os.path.basename(self.path); time.sleep(RTT)
        try: data = open('hls/' + name, 'rb').read()
        except OSError: self.send_error(404); return
        log.append((time.time(), name))
        self.send_response(200); self.send_header('Content-Length', str(len(data))); self.send_header('Content-Type', 'video/mp2t' if name.endswith('ts') else 'application/vnd.apple.mpegurl'); self.end_headers()
        try:
            for i in range(0, len(data), 16384):
                part = data[i:i + 16384]
                with gate:  # all downloads share the network
                    free[0] = max(free[0], time.time()) + len(part) * 8 / MBIT / 1e6; until = free[0]
                time.sleep(max(0, until - time.time())); self.wfile.write(part)
        except OSError: pass
class H(http.server.ThreadingHTTPServer): daemon_threads = True
threading.Thread(target=H(('127.0.0.1', SP), Server).serve_forever, daemon=True).start()
out = open('log-carga', 'w')
p = subprocess.Popen([B, '-rc', '/dev/null', '-n', 'Prueba carga', '-nh', '-m', '02:00:00:00:73:88', '-p', str(P), '-vs', os.environ.get('SINK', 'fakesink sync=true'), '-as', 'fakesink sync=true', '-vsync', 'no', '-hls', '-d'], stdout=out, stderr=out); time.sleep(1.5)
S = {'X-Apple-Session-ID': str(uuid.uuid4())}
def con(): return socket.create_connection(('127.0.0.1', P + 1), 5)
def req(c, m, u, b=b'', h={}):
    c.sendall((f'{m} {u} HTTP/1.1\r\n' + ''.join(f'{k}: {x}\r\n' for k, x in {**S, **h, 'Content-Length': len(b)}.items()) + '\r\n').encode() + b); d = b''
    while b'\r\n\r\n' not in d:
        x = c.recv(65536)
        if not x: return b''
        d += x
    q, d = d.split(b'\r\n\r\n', 1); n = re.search(rb'(?i)content-length: *(\d+)', q); n = int(n[1]) if n else 0
    while len(d) < n: d += c.recv(65536)
    return d
e = con(); req(e, 'POST', '/reverse', h={'Upgrade': 'PTTH/1.0', 'Connection': 'Upgrade', 'X-Apple-Purpose': 'event'}); c = con()
def pos():
    d = req(c, 'GET', '/playback-info')
    try: return plistlib.loads(d)['position']
    except Exception: return None
def moves(target, most=30):  # time until it has played 0.3 s there, and stops in the next 6 s
    t = time.time(); y = None
    while time.time() - t < most:
        y = pos()
        if y is not None and target + .3 < y < target + 8: break
        time.sleep(.03)
    else: return '%s' % None, 0
    first = time.time() - t; last = y; at = time.time(); stop = 0
    while time.time() - t < first + 6:
        y = pos()
        if y is not None and y > last + .001: stop = max(stop, time.time() - at); last = y; at = time.time()
        time.sleep(.03)
    return '%.1f s' % (first - .3), max(stop, time.time() - at)
def variants(since): return ' '.join(f'{k}x{v}' for k, v in collections.Counter(re.sub(r'_\d+\.ts', '', n) for t, n in log if t >= since and n.endswith('ts')).items())
try:
    r = []
    def step(name, act, target):
        t = time.time(); act(); first, stop = moves(target); r.append(f'{name} {first}' + (f' (then stops {stop:.1f} s)' if stop > .4 else '') + f' [{variants(t)}]')
    seek = lambda x: (lambda: req(c, 'POST', f'/scrub?position={x}'))
    def play(start): return lambda: req(c, 'POST', '/play', plistlib.dumps({'uuid': str(uuid.uuid4()), 'Content-Location': f'http://127.0.0.1:{SP}/master.m3u8', 'Start-Position-Seconds': start}, fmt=plistlib.FMT_BINARY), {'Content-Type': 'application/x-apple-binary-plist'})
    step('play', play(START), START)
    if START: y = pos(); step('seek to the same place', seek(y + .018), y)
    step('seek far', seek(62.5), 62.5); step('back', seek(21.0), 21.0); step('near', seek(33.5), 33.5); step('next video', play(52.0), 52.0)
    print(f'{MBIT:g} Mbit/s {RTT * 1000:g} ms from {START:g} s |', ' | '.join(r), flush=True)
finally: p.terminate(); p.wait(8)
