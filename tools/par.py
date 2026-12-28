# par.py C_BINARY RUST_BINARY: the same requests of a client to both, and the differences in the replies.
# Mirror, music, YouTube with playlists by /action, advertisements, a web video, PIN, password. hls/ as for cambio.py.
import sys, subprocess, socket, re, time, uuid, plistlib, threading, queue, hashlib, os
BIN = 'application/x-apple-binary-plist'; OCTETS = 'application/octet-stream'
ID = lambda name: str(uuid.uuid5(uuid.NAMESPACE_DNS, name))  # UxPlay stops if it has not 36 letters
P = lambda d: plistlib.dumps(d, fmt=plistlib.FMT_BINARY)
WEB = 7391
class Conn:
    def __init__(s, t, port): s.t = t; s.c = socket.create_connection(('127.0.0.1', port + 1), 5); s.c.settimeout(6); s.n = 0; s.over = False
    def r(s, m, u, body=b'', http=False, ct=None, note=True, **h):
        s.n += 1; head = {'User-Agent': 'AirPlay/980.77.1', 'Content-Length': len(body), **{k.replace('_', '-'): v for k, v in h.items()}}
        if ct: head['Content-Type'] = ct
        if not http and 'X-Apple-Session-ID' not in head: head['CSeq'] = s.n
        st, hd, d = 'CLOSED', {}, b''
        if not s.over:
            try:
                s.c.sendall((f'{m} {u} {"HTTP/1.1" if http else "RTSP/1.0"}\r\n' + ''.join(f'{k}: {v}\r\n' for k, v in head.items()) + '\r\n').encode() + body)
                while b'\r\n\r\n' not in d:
                    x = s.c.recv(65536)
                    if not x: raise ConnectionError
                    d += x
                q, d = d.split(b'\r\n\r\n', 1); q = q.decode().split('\r\n'); st = q[0]; hd = dict(l.split(': ', 1) for l in q[1:] if ': ' in l)
                while len(d) < int(hd.get('Content-Length', 0)): d += s.c.recv(65536)
            except TimeoutError: st = 'SILENCE'
            except OSError: s.over = True
        if note: s.t.append((f'{m} {u}', st, tuple(sorted((k, v) for k, v in hd.items() if k not in ('Content-Length', 'WWW-Authenticate', 'Date'))), shape(d)))
        return st, hd, d
def items(v): return [] if not v else sorted([v[1:1 + v[0]].decode()] + items(v[1 + v[0]:]))  # the order says nothing
def shape(d):  # what a body says, without what is always different
    if not d: return ''
    try: v = plistlib.loads(d)
    except Exception: return f'{len(d)} bytes' if b'volume' not in d else d.decode()
    def f(k, v):
        if isinstance(v, dict): return {a: f(a, b) for a, b in sorted(v.items())}
        if isinstance(v, list): return [f(k, x) for x in v]
        if k.endswith('Port') or k in ('position', 'duration', 'start', 'pk', 'salt', 'proof', 'epk', 'authTag') or 'BufferFull' in k or 'KeepUp' in k: return type(v).__name__
        if k in ('txtAirPlay', 'txtRAOP'): v = items(re.sub(rb'pk=[0-9a-f]{64}', b'pk=' + b'0' * 64, v))
        return f'{len(v)} bytes' if isinstance(v, bytes) and len(v) > 40 and k not in ('txtAirPlay', 'txtRAOP') else v
    return str(f('', v))
def pair(a, **h):
    v = bytes([1, 0, 0, 0]) + b'\x09' + bytes(31) + b'\x58' + b'\x66' * 31
    a.r('POST', '/pair-verify', v, ct=OCTETS, **h); a.r('POST', '/pair-setup', b'\x58' + b'\x66' * 31, ct=OCTETS, **h); a.r('POST', '/pair-verify', v, ct=OCTETS, **h)
def fairplay(a):  # the public messages that open a session: version 3, mode 0
    a.r('POST', '/fp-setup', b'FPLY\x03\x01\x01\0\0\0\0\x04\x02\0\0\xbb', ct=OCTETS); a.r('POST', '/fp-setup', b'FPLY\x03\x01\x03\0\0\0\0\x98' + bytes(152), ct=OCTETS)
def key(): return b'FPLY\x01\x02\x01\0\0\0\0\x3c\0\0\0\0' + bytes(56)
def setup(a, mirror, **h): return a.r('SETUP', 'rtsp://127.0.0.1/1', P({'deviceID': '02:00:00:00:00:99', 'name': 'Prueba', 'model': 'iPhone0,0', 'eiv': bytes(16), 'ekey': key(), 'timingProtocol': 'NTP', 'timingPort': T.getsockname()[1], 'isScreenMirroringSession': mirror}), ct=BIN, **h)
T = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); T.bind(('127.0.0.1', 7390))
def stream(a, **s): return a.r('SETUP', 'rtsp://127.0.0.1/1', P({'streams': [s]}), ct=BIN)
def mirror(t, port, _):
    a = Conn(t, port); a.r('GET', '/info', P({'qualifier': ['txtAirPlay']}), ct=BIN); a.r('GET', '/info'); a.r('OPTIONS', '*'); pair(a); fairplay(a); setup(a, True)
    a.r('GET', '/info'); a.r('GET_PARAMETER', '*', b'volume\r\n', ct='text/parameters'); a.r('GET_PARAMETER', '*'); a.r('RECORD', '*'); stream(a, type=110, streamConnectionID=5); stream(a, type=96, ct=8, spf=480, audioFormat=0x1000000, usingScreen=True, controlPort=7390, isMedia=True)
    a.r('POST', '/audioMode', P({'audioMode': 'default'}), ct=BIN); a.r('POST', '/feedback'); a.r('SET_PARAMETER', '*', b'volume: -11.5\r\n', ct='text/parameters'); a.r('GET_PARAMETER', '*', b'volume\r\n', ct='text/parameters')
    b = Conn(t, port); b.r('GET', '/info'); a.r('TEARDOWN', '*', P({'streams': [{'type': 96}]}), ct=BIN); a.r('TEARDOWN', '*', P({'streams': [{'type': 110}]}), ct=BIN); time.sleep(.5); a = Conn(t, port); a.r('ANNOUNCE', '*'); a.r('POST', '/unknown'); a.r('GET', '/unknown'); a.r('TEARDOWN', '*', P({}), ct=BIN)
def music(t, port, _):
    a = Conn(t, port); a.r('GET', '/info'); pair(a); fairplay(a); setup(a, False); a.r('SET_PARAMETER', '*', b'\xff\xd8' + bytes(99), ct='image/jpeg'); stream(a, type=96, ct=2, spf=352, audioFormat=0x40000, controlPort=7390); a.r('RECORD', '*')
    a.r('SET_PARAMETER', '*', b'progress: 1/44100/441000\r\n', ct='text/parameters'); a.r('SET_PARAMETER', '*', b'mlit\0\0\0\x0cminm\0\0\0\x04Song', ct='application/x-dmap-tagged'); a.r('SET_PARAMETER', '*'); a.r('FLUSH', '*', RTP_Info='seq=5;rtptime=100'); a.r('POST', '/feedback'); a.r('TEARDOWN', '*', P({'streams': [{'type': 96}]}), ct=BIN); a.r('TEARDOWN', '*')
def beacon(t, port, _):
    c = socket.create_connection(('127.0.0.1', port + 1), 5); c.settimeout(4); c.sendall(b'GET /info?txtAirPlay?txtRAOP RTSP/1.0\r\n\r\n'); d = b''
    try:
        while (x := c.recv(65536)): d += x
    except OSError: pass
    q, _, d = d.partition(b'\r\n\r\n'); t.append(('beacon', q.split(b'\r\n')[0].decode(), (), shape(d)))
def video(t, port, _):
    S = {'X-Apple-Session-ID': str(uuid.uuid4())}; ev = queue.Queue(); e = Conn(t, port); a = Conn(t, port); pair(a, **S)
    h = lambda m, u, d=None, **k: a.r(m, u, P(d) if d is not None else b'', True, BIN if d is not None else None, **S, **k)
    h('GET', '/server-info'); e.r('POST', '/reverse', b'', True, **S, Upgrade='PTTH/1.0', Connection='Upgrade', X_Apple_Purpose='event')
    def listen():
        d = b''; e.c.settimeout(None)
        while True:
            try: x = e.c.recv(65536)
            except OSError: return
            if not x: return
            d += x
            while b'\r\n\r\n' in d:
                q, r = d.split(b'\r\n\r\n', 1); n = re.search(rb'(?i)content-length: *(\d+)', q); n = int(n[1]) if n else 0
                if len(r) < n: break
                b, d = r[:n], r[n:]
                if q.startswith(b'POST'): e.c.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n'); b = plistlib.loads(b); 'request' in b and ev.put((q.split(b'\r\n')[0].decode(), b))
    if not e.over: threading.Thread(target=listen, daemon=True).start()
    media = open('hls/m.m3u8').read(); media = re.sub(r'(?m)^([^#\n]+)$', rf'http://127.0.0.1:{WEB}/\1', media)
    master = '#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,CODECS="avc1.4D401F,mp4a.40.2",RESOLUTION=1280x720,FRAME-RATE=30\nmlhls://localhost/v.m3u8\n'
    def lists(name):
        for _ in range(2):
            try: line, d = ev.get(timeout=5)
            except queue.Empty: t.append((name, 'NO REQUEST', (), '')); return
            q = d.get('request', {}); u = q.get('FCUP_Response_URL', '?'); t.append((name + ' asks for', line, tuple(sorted(d)), str(sorted((k, v) for k, v in q.items() if 'ClientRef' not in k and 'RequestID' not in k and 'ession' not in k and k != 'FCUP_Response_Headers'))))
            h('POST', '/action', {'type': 'unhandledURLResponse', 'params': {'FCUP_Response_StatusCode': 200, 'FCUP_Response_RequestID': q.get('FCUP_Response_RequestID', 1), 'FCUP_Response_URL': u, 'FCUP_Response_Data': (master if 'master' in u else media).encode()}})
    def until(f):
        x = time.time()
        while time.time() - x < 10:
            st, _, d = a.r('GET', '/playback-info', b'', True, note=False, **S)
            try: y = plistlib.loads(d)['position']
            except Exception: y = None
            if f(y): return
            time.sleep(.1)
        t.append(('WAIT', 'IN VAIN', (), ''))
    play = lambda u, start=0.0, where='mlhls://localhost/master.m3u8': h('POST', '/play', {'uuid': ID(u), 'Content-Location': where, 'Start-Position-Seconds': start, 'clientProcName': 'YouTube'})
    remove = lambda u: h('POST', '/action', {'type': 'playlistRemove', 'params': {'item': {'uuid': ID(u)}}})
    play('ad'); lists('advertisement'); until(lambda y: y and y > .5); h('GET', '/playback-info')
    for k in ('selectedMediaArray', 'reverseEndTime', 'forwardEndTime', 'actionAtItemEnd', 'interstitialEvents', 'textMarkupArray', 'isInterestedInDateRange', 'other'): h('PUT', '/setProperty?' + k, {'value': 0})
    for k in ('playbackAccessLog', 'playbackErrorLog'): h('POST', '/getProperty?' + k)
    remove('ad'); h('GET', '/playback-info'); play('film', 10.0); lists('video'); until(lambda y: y and y > 10.3); h('POST', '/rate?value=0.000000'); h('GET', '/playback-info'); h('POST', '/scrub?position=30.000000'); h('POST', '/rate?value=1.000000'); until(lambda y: y and y > 30.3); h('GET', '/playback-info')
    remove('film'); play('film', 10.0); until(lambda y: y and y > 29); h('GET', '/playback-info'); a.r('POST', '/fp-setup2', b'x' * 16, True, OCTETS, **S); h('POST', '/action', {'type': 'other', 'params': {}}); h('POST', '/action'); a.r('POST', '/feedback', **S); a.r('OPTIONS', '*', **S)
    play('web', 5.0, f'http://127.0.0.1:{WEB}/m.m3u8'); until(lambda y: y and y > 5.3); h('GET', '/playback-info'); h('POST', '/stop'); h('GET', '/playback-info'); h('POST', '/unknown'); h('POST', '/play', {'uuid': ID('x')})
def pin(t, port, p):
    a = Conn(t, port); a.r('GET', '/info'); pair(a); a.r('POST', '/pair-pin-start'); a.r('POST', '/pair-setup-pin', P({'method': 'pin', 'user': '02:00:00:00:00:99'}), ct=BIN); fairplay(a); setup(a, True)
    b = Conn(t, port); b.r('POST', '/pair-setup-pin', b'x', ct=OCTETS)
def password(t, port, p):
    a = Conn(t, port); pair(a); fairplay(a); _, hd, _ = setup(a, True); m = lambda s: hashlib.md5(s.encode()).hexdigest()
    for word in ('wrong', 'secreto'):
        n = re.search('nonce="([^"]*)"', hd.get('WWW-Authenticate', '')); t.append(('challenge', re.sub('nonce="[0-9a-f]{32}"', 'NONCE', hd.get('WWW-Authenticate', '')), (), '')); n = n[1] if n else ''
        x = m(m(f'AirPlay:raop:{word}') + f':{n}:' + m('SETUP:rtsp://127.0.0.1/1')); _, hd, _ = setup(a, True, Authorization=f'Digest username="AirPlay", realm="raop", nonce="{n}", uri="rtsp://127.0.0.1/1", response="{x}"')
CASES = [(mirror, []), (music, []), (beacon, []), (video, []), (pin, ['-pin', '1234', '-reg', 'REG']), (password, ['-pw', 'secreto'])]
def run(binary, kind, port, case, options):
    reg = f'reg-{kind}'; open(reg, 'w').write('A' * 43 + '=,02:00:00:00:00:01,nobody\n'); options = [reg if o == 'REG' else o for o in options]; t = []
    log = open(f'par-{kind}.log', 'a'); p = subprocess.Popen([binary, '-rc', '/dev/null', '-n', 'Prueba par', '-nh', '-m', '02:00:00:00:0c:0c', '-p', str(port), '-key', f'key-{kind}', '-vs', 'fakesink sync=true', '-as', '0', '-vsync', 'no', '-hls', *options], stdout=log, stderr=log); time.sleep(2.5)
    try: case(t, port, p)
    except Exception as e: t.append(('CASE', repr(e), (), ''))
    time.sleep(.3); t.append(('alive', str(p.poll()), (), '')); p.terminate()
    try: p.wait(8)
    except subprocess.TimeoutExpired: p.kill()
    return t
w = subprocess.Popen([sys.executable, '-m', 'http.server', str(WEB), '--bind', '127.0.0.1', '-d', 'hls'], stderr=subprocess.DEVNULL)
try:
    for case, options in CASES:
        if len(sys.argv) > 3 and case.__name__ not in sys.argv[3:]: continue
        c, r = run(sys.argv[1], 'c', 7300, case, options), run(sys.argv[2], 'rust', 7310, case, options); same = sum(x == y for x, y in zip(c, r)); print(f'== {case.__name__}: {same} of {max(len(c), len(r))} replies are the same', flush=True)
        for i, (x, y) in enumerate(zip(c, r)):
            if x != y: print('  ', x[0], f'(after {c[i - 1][0]})', x[1] if x[1] == y[1] else '', *(f'\n      C    {a}\n      Rust {b}' for a, b in zip(x[1:], y[1:]) if a != b), flush=True)
        if len(c) != len(r): print('   other number of replies', len(c), len(r))
finally: w.terminate()
