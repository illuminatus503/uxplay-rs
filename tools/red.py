# uso: red.py binario puerto  -> pruebas de red contra una version
import socket,plistlib,re,subprocess,sys,time,os,struct,uuid,random
B,P=sys.argv[1],int(sys.argv[2]); tag=B.split('-')[-1]; bp=lambda d:plistlib.dumps(d,fmt=plistlib.FMT_BINARY); BIN='application/x-apple-binary-plist'
os.environ['MALLOC_PERTURB_']='165'
def abre():
    global p,log; log=open(f'log-red-{tag}','a'); p=subprocess.Popen(['stdbuf','-oL',B,'-n','PruebaRed'+tag,'-nh','-m','02:00:00:00:%02x:01'%(P%251),'-p',str(P),'-vs',os.environ.get('VS','fakesink'),'-as','0','-vsync','no','-hls'],stdout=log,stderr=subprocess.STDOUT); time.sleep(2.5)
def cierra():
    if p.poll() is None:
        p.terminate()
        try: p.wait(6)
        except Exception: p.kill(); return 'NO CIERRA'
    return p.returncode
class C:
    def __init__(s): s.c=socket.create_connection(('127.0.0.1',P+1),5); s.c.settimeout(5); s.n=0
    def r(s,m,u,b=b'',h={},v='RTSP/1.0'):
        s.n+=1; H={**({'CSeq':s.n} if v[0]=='R' else {}),**h,'Content-Length':len(b)}
        s.c.sendall((f'{m} {u} {v}\r\n'+''.join(f'{k}: {x}\r\n' for k,x in H.items())+'\r\n').encode()+b); d=b''
        while b'\r\n\r\n' not in d:
            x=s.c.recv(65536)
            if not x: return 0,b''
            d+=x
        q,x=d.split(b'\r\n\r\n',1); L=re.search(rb'(?i)content-length: *(\d+)',q); L=int(L[1]) if L else 0
        while len(x)<L: x+=s.c.recv(65536)
        return int(q.split()[1]),x
def duplica():
    k=C(); u=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); u.bind(('127.0.0.1',0))
    k.r('SETUP','rtsp://x/1',bp({'eiv':b'1'*16,'ekey':b'2'*72,'deviceID':'AA:BB:CC:DD:EE:FF','model':'iPhone','name':'x','timingProtocol':'NTP','timingPort':u.getsockname()[1],'isScreenMirroringSession':True}),{'Content-Type':BIN})
    s,x=k.r('SETUP','rtsp://x/1',bp({'streams':[{'type':110,'streamConnectionID':12345}]}),{'Content-Type':BIN})
    port=plistlib.loads(x)['streams'][0]['dataPort']; return k,u,port
def t647():
    res=[]
    for i in range(3):
        try:
            k,u,port=duplica(); d=socket.create_connection(('127.0.0.1',port),3); d.sendall(b'\0'*40); time.sleep(.3)
            d.setsockopt(socket.SOL_SOCKET,socket.SO_LINGER,struct.pack('ii',1,0)); d.close(); time.sleep(.5); k.c.close(); time.sleep(2.5); res.append('ok')
        except Exception as e: res.append(type(e).__name__); time.sleep(2)
    return res
def H(): return {'X-Apple-Session-ID':str(uuid.uuid4())}
def t617():
    h=H(); a=C(); up={**h,'Upgrade':'PTTH/1.0','Connection':'Upgrade','X-Apple-Purpose':'event'}
    r1=a.r('POST','/reverse',h=up,v='HTTP/1.1')[0]; b=C()
    b.c.settimeout(3)
    try: r2=b.r('POST','/reverse',h=up,v='HTTP/1.1')[0]
    except Exception as e: r2=type(e).__name__
    try: b.c.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n')
    except Exception: pass
    time.sleep(1); return r1,r2,'vivo' if p.poll() is None else 'CAIDO'
def play(c,h,u='ok.mp4',**k): return c.r('POST','/play',bp({'uuid':str(uuid.uuid4()),'Content-Location':'http://127.0.0.1:8831/'+u,'Start-Position-Seconds':0.0,**k}),{**h,'Content-Type':BIN},'HTTP/1.1')[0]
def pos(c,h):
    s,x=c.r('GET','/playback-info',h=h,v='HTTP/1.1'); m=re.search(rb'<key>position</key>\s*<real>([\d.]+)',x); return round(float(m[1]),1) if m else None
def t624():
    h1,h2=H(),H(); a,b=C(),C(); play(a,h1); time.sleep(1.5); play(b,h2); time.sleep(1.5); x=pos(b,h2); a.r('POST','/stop',h=h1,v='HTTP/1.1'); time.sleep(1.5); y=pos(b,h2); return ('sigue' if y and x is not None and y>x else 'PARADO',x,y)
def t626():
    h=H(); a=C(); play(a,h); a.r('POST','/scrub?position=3.0',h=h,v='HTTP/1.1'); time.sleep(1.5); y=pos(a,h); return ('salta' if y and y>=3 else 'PERDIDO',y)
def t596():
    h=H(); a=C(); return a.r('POST','/action',bp({'type':'playlistRemove','params':{'item':{'uuid':'x'}}}),{**h,'Content-Type':BIN},'HTTP/1.1')[0]
def malos():
    j=[b'',b'x',b'bplist00',b'bplist00'+b'\xff'*60,bp({}),bp([]),bp('x')]
    L=[]
    for u in('/play','/action','/reverse','/fp-setup2','/scrub?position=','/rate?value=x','/stop','/getProperty?'): L+=[('POST',u,b,'HTTP/1.1') for b in j]
    L+=[('PUT','/setProperty',b,'HTTP/1.1') for b in j]+[('PUT','/setProperty?x',b,'HTTP/1.1') for b in j]
    for t in('uuid','Content-Location','clientProcName','Start-Position-Seconds'):
        for v in(1,b'z',[],{},'','x'): L.append(('POST','/play',bp({'uuid':'u%d'%len(L),'Content-Location':'mlhls://localhost/master.m3u8','clientProcName':'YouTube','Start-Position-Seconds':0.0,t:v}),'HTTP/1.1'))
    d0={'type':'unhandledURLResponse','params':{'FCUP_Response_URL':'mlhls://localhost/master.m3u8','FCUP_Response_Data':b'#EXTM3U\n'}}
    A=[{'type':'playlistRemove','params':{'item':{}}},{'type':'playlistRemove','params':{'item':{'uuid':5}}},{'type':'playlistInsert','params':{'item':{'uuid':5}}},{'type':5},{'type':'x','params':{}},d0]
    for v in(b'',b'\n',b'#EXTM3U\n\0\0',b'#EXTM3U\n#EXT-X-STREAM-INF:',b'#EXTM3U\n#EXT-X-MEDIA:URI="'): A.append({'type':'unhandledURLResponse','params':{'FCUP_Response_URL':'mlhls://localhost/master.m3u8','FCUP_Response_Data':v}})
    AC=[bp(a) for a in A]
    ok=bp({'uuid':'uu','Content-Location':'mlhls://localhost/master.m3u8','clientProcName':'YouTube','Start-Position-Seconds':0.0})
    R=[(m,u,b,'RTSP/1.0') for m,u in(('GET','/info'),('POST','/pair-setup'),('POST','/pair-verify'),('POST','/fp-setup'),('POST','/pair-setup-pin'),('POST','/audioMode'),('SETUP','rtsp://x/1'),('TEARDOWN','rtsp://x/1'),('FLUSH','rtsp://x/1'),('SET_PARAMETER','x'),('GET_PARAMETER','x'),('RECORD','x'),('OPTIONS','*')) for b in j]
    for q in({'streams':[{}]},{'streams':[1]},{'streams':[{'type':110}]},{'streams':[{'type':96}]},{'streams':[{'type':96,'ct':99,'audioFormat':'x'}]},{'eiv':b'','ekey':b''},{'eiv':b'1'*16,'ekey':b'2'*72},{'eiv':b'1'*16,'ekey':b'2'*72,'deviceID':3,'name':[],'model':b'','timingProtocol':4,'timingPort':'x'}): R.append(('SETUP','rtsp://x/1',bp(q),'RTSP/1.0'))
    n=caidas=0; cu=[]
    def una(seq,h):
        nonlocal n,caidas
        try:
            c=C(); c.c.settimeout(1.5)
            for m,u,b,v in seq: n+=1; c.r(m,u,b,{**h,'Content-Type':BIN} if v[0]=='H' else {'Content-Type':BIN},v)
            c.c.close()
        except Exception: pass
        time.sleep(.02)
        if p.poll() is not None: caidas+=1; cu.append((seq[-1][:2],p.returncode,seq[-1][2][:70])); abre()
    for x in L: una([x],H())
    for a in AC: una([('POST','/play',ok,'HTTP/1.1'),('POST','/action',a,'HTTP/1.1')],H())
    for x in R: una([x],{})
    return f'{n} peticiones, caidas {caidas}',cu
abre()
for nom,f in(('647 corte y volver a duplicar x3',t647),('617 segundo reverse',t617),('624 stop de sesion vieja',t624),('626 salto antes de estar listo',t626),('596 quitar video ya cerrado',t596),('545 datos malformados',malos)):
    try: r=f()
    except Exception as e: r=repr(e)
    print(tag,'|',nom,'|',r,'' if p.poll() is None else f'CAIDO {p.returncode}',flush=True)
    if nom[0]!='5': cierra(); time.sleep(.3); abre()
print(tag,'fin',cierra())
