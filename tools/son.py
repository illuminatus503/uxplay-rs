# son.py BINARY PORT SECONDS STALL_MS LOSS EVERY [options]: records what the speaker would play, and
# counts the breaks. In the folder: tone.eld and stalls (target/release/examples/stalls). For music:
# SOUND=tone.alac, packets of 352 samples that are not compressed, each after its length in 2 bytes.
import sys, subprocess, time, os, array, threading
B, P, N, H, L, E = sys.argv[1:7]; X = sys.argv[7:]; SOUND = os.environ.get('SOUND', 'tone.eld')
S = 'prueba_son_' + P
module = subprocess.run(['pactl', 'load-module', 'module-null-sink', 'sink_name=' + S, 'rate=48000'], capture_output=True, text=True).stdout.strip()
r = p = None; parts = []
def read():
    while data := r.stdout.read1(65536): parts.append((time.clock_gettime(time.CLOCK_MONOTONIC), data))
try:
    log = open('log-' + S, 'w')
    p = subprocess.Popen([B, '-rc', '/dev/null', '-n', 'Prueba son', '-nh', '-m', '02:00:00:00:73:77', '-p', P, '-vs', 'fakesink', '-vsync', 'no', '-hls', '-d', *X], stdout=log, stderr=log, env={**os.environ, 'PULSE_SINK': S})
    time.sleep(2.5)
    r = subprocess.Popen(['parec', '-d', S + '.monitor', '--format=s16le', '--rate=48000', '--channels=1', '--latency-msec=10'], stdout=subprocess.PIPE)
    t = threading.Thread(target=read); t.start(); time.sleep(.5)
    q = subprocess.Popen(['./stalls', '127.0.0.1:%d' % (int(P) + 1), SOUND, N, H, L, E], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    first, last = ((q.stdout.readline(), time.clock_gettime(time.CLOCK_MONOTONIC))[1] for _ in range(2))
    said = q.communicate()[1]; time.sleep(.3)
finally:
    for z in (r, p):
        if z: z.terminate(); z.wait(8)
    subprocess.run(['pactl', 'unload-module', module])
t.join()
a = array.array('h', b''.join(d for _, d in parts))
total = len(a)
ends = []; n = 0
for at, data in parts: n += len(data) // 2; ends.append((n, at - n / 48000))
# When a sample was heard. The recording can have holes, so only what is near it counts.
def heard(k): return min(z for n, z in ends if k - 48000 < n < k + 48000) + k / 48000
loud = [k for k in range(0, total, 8) if abs(a[k]) > 300]
if not loud: print('NO SOUND', said[-300:]); sys.exit(1)
i, j = loud[0], loud[-1]
begin, end = heard(i) - first, heard(j) - last
breaks = []; quiet = 0
for k in range(i, j):
    if abs(a[k]) < 30: quiet += 1
    else:
        if quiet >= 96: breaks.append(((k - i) / 48000, quiet / 48))
        quiet = 0
s = a[i:j]
d = [abs(s[k] - 2 * s[k - 1] + s[k - 2]) for k in range(2, len(s))]; limit = sorted(d)[len(d) // 2] * 6 + 60; clicks = []; before = -9999
for k, v in enumerate(d):
    if v > limit:
        if k - before > 480: clicks.append(round(k / 48000, 2))
        before = k
print(f'stall {H} ms every {E} s, loss 1/{L} | breaks {len(breaks)} ({sum(b for _, b in breaks):.0f} ms) clicks {len(clicks)} {clicks[:6]} | delay: begin {begin * 1000:.0f} ms, end {end * 1000:.0f} ms | last break at {breaks[-1][0] if breaks else 0:.1f} s |', said.strip()[-60:], flush=True)
