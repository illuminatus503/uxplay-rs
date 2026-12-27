# par.py: the requests that an iPhone sends for a video, to two receivers (./uxplay-inst and ./uxplay-rust), to compare the replies
import sys,subprocess,socket,re,time,uuid,plistlib
def corre(b,port):
    p=subprocess.Popen(['./uxplay-'+b,'-n','Par'+b,'-nh','-m','02:00:00:00:0c:0c','-p',str(port),'-vs','fakesink sync=true','-as','0','-vsync','no','-hls'],stdout=open('par-'+b+'.log','w'),stderr=subprocess.STDOUT); time.sleep(2.5)
    c=socket.create_connection(('127.0.0.1',port+1),5); c.settimeout(6); S=str(uuid.uuid4()); out=[]
    def r(m,u,body=b'',pr='HTTP/1.1',ct=None):
        h={'X-Apple-Session-ID':S,'User-Agent':'AirPlay/980.77.1','Content-Length':len(body)}
        if ct: h['Content-Type']=ct
        try: c.sendall(b'')
        except OSError: pass
        if out and out[-1][2]=='CIERRA': out.append((m,u,'CIERRA')); return b''
        try: c.sendall((f'{m} {u} {pr}\r\n'+''.join(f'{k}: {v}\r\n' for k,v in h.items())+'\r\n').encode()+body)
        except OSError: out.append((m,u,'CIERRA')); return b''
        d=b''
        try:
            while b'\r\n\r\n' not in d:
                x=c.recv(65536)
                if not x: out.append((m,u,'CIERRA')); return b''
                d+=x
        except Exception as e: out.append((m,u,type(e).__name__)); return b''
        q,x=d.split(b'\r\n\r\n',1); L=re.search(rb'(?i)content-length: *(\d+)',q); L=int(L[1]) if L else 0
        while len(x)<L: x+=c.recv(65536)
        t=re.search(rb'(?i)content-type: *([^\r]*)',q); out.append((m,u,q.split(b'\r\n')[0].decode(),(t[1].decode() if t else '-'),len(x) if u not in('/playback-info','/server-info') else sorted(set(re.findall(rb'<key>([^<]*)',x))))); return x
    o='application/octet-stream'; v=bytes([1,0,0,0])+b'\x09'+bytes(31)+b'\x58'+b'\x66'*31
    r('POST','/pair-verify',v,'RTSP/1.0',o); r('POST','/pair-setup',b'\x58'+b'\x66'*31,'RTSP/1.0',o); r('POST','/pair-verify',v,'RTSP/1.0',o)
    r('GET','/server-info'); P=lambda d:plistlib.dumps(d,fmt=plistlib.FMT_BINARY); B='application/x-apple-binary-plist'
    r('POST','/play',P({'uuid':'11111111-2222-3333-4444-555555555555','Content-Location':'http://127.0.0.1:8841/m.m3u8','Start-Position-Seconds':0.0}),ct=B); time.sleep(3)
    for k in ('selectedMediaArray','reverseEndTime','forwardEndTime','actionAtItemEnd','mediaCharacteristicsForPreferredCustomMediaSelectionSchemes'): r('PUT','/setProperty?'+k,P({'value':0}),ct=B)
    for k in ('playbackAccessLog','playbackErrorLog'): r('POST','/getProperty?'+k)
    r('GET','/playback-info'); r('POST','/rate?value=0.000000'); r('POST','/scrub?position=20.000000'); r('POST','/rate?value=1.000000'); r('POST','/action',P({'type':'playlistRemove','params':{'item':{'uuid':'11111111-2222-3333-4444-555555555555'}}}),ct=B); r('POST','/fp-setup2',b'x'*16,ct=o); r('POST','/stop'); r('GET','/playback-info'); r('POST','/desconocida')
    out.append(('','vivo',p.poll())); p.terminate(); p.wait(8); return out
w=subprocess.Popen([sys.executable,'-m','http.server','8841','--bind','127.0.0.1','-d','hls'],stderr=subprocess.DEVNULL)
try: a=corre('inst',7300); b=corre('rust',7320)
finally: w.terminate()
for x,y in zip(a,b): print('igual ' if x==y else 'DISTINTO',x if x==y else f'\n   C    {x}\n   Rust {y}')
