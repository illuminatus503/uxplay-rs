import ctypes,socket,plistlib,uuid,time,re,subprocess,sys,os,signal
X=ctypes.CDLL('libX11.so.6'); X.XOpenDisplay.restype=ctypes.c_void_p; UL=ctypes.c_ulong
D=ctypes.c_void_p(X.XOpenDisplay(b':9')); X.XDefaultRootWindow.restype=UL; R=UL(X.XDefaultRootWindow(D))
def vent():
    a,b=UL(),UL(); k=ctypes.POINTER(UL)(); n=ctypes.c_uint(); X.XQueryTree(D,R,ctypes.byref(a),ctypes.byref(b),ctypes.byref(k),ctypes.byref(n)); c=0
    for i in range(n.value):
        nm=ctypes.c_char_p()
        if X.XFetchName(D,UL(k[i]),ctypes.byref(nm)) and nm.value and nm.value.startswith(b'PruebaVent'): c+=1
    return c
web=subprocess.Popen([sys.executable,'-m','http.server','8831','--bind','127.0.0.1','-d','hls'],stderr=subprocess.DEVNULL)
log=open('logv','w'); p=subprocess.Popen([sys.argv[1],'-rc','/dev/null','-n','PruebaVent','-nh','-m','02:00:00:00:00:0a','-p','7345','-vs','xvimagesink','-fs','-as','0','-vsync','no','-hls'],stdout=log,stderr=subprocess.STDOUT,env={**os.environ,'DISPLAY':':9'}); time.sleep(2.5)
def con(): return socket.create_connection(('127.0.0.1',7346),5)
def req(c,m,u,b=b'',h={},v='HTTP/1.1'):
    c.sendall((f'{m} {u} {v}\r\n'+''.join(f'{k}: {x}\r\n' for k,x in {**h,'Content-Length':len(b)}.items())+'\r\n').encode()+b); d=b''
    while b'\r\n\r\n' not in d:
        x=c.recv(65536)
        if not x: return
        d+=x
    q,x=d.split(b'\r\n\r\n',1); L=re.search(rb'(?i)content-length: *(\d+)',q); L=int(L[1]) if L else 0
    while len(x)<L: x+=c.recv(65536)
def ctl(): c=con(); req(c,'GET','/info',h={'CSeq':'1'},v='RTSP/1.0'); return c
def vid():
    H={'X-Apple-Session-ID':str(uuid.uuid4())}; e=con(); req(e,'POST','/reverse',h={**H,'Upgrade':'PTTH/1.0','Connection':'Upgrade','X-Apple-Purpose':'event'}); c=con(); return H,c,e
def play(v): req(v[1],'POST','/play',plistlib.dumps({'uuid':str(uuid.uuid4()),'Content-Location':'http://127.0.0.1:8831/ok.mp4','Start-Position-Seconds':0.0},fmt=plistlib.FMT_BINARY),{**v[0],'Content-Type':'application/x-apple-binary-plist'})
def stop(v): req(v[1],'POST','/stop',h=v[0]); v[1].close(); v[2].close()
def espera(n,t):
    a=time.time()
    while time.time()-a<t:
        if vent()==n: return round(time.time()-a,1)
        time.sleep(.05)
    return None
try:
    for vuelta in (1,2):
        k=ctl(); v=vid(); play(v); print(vuelta,'ventana abierta en',espera(1,8)); time.sleep(2)
        stop(v); v=vid(); t=time.time(); m=9
        while time.time()-t<3.5: m=min(m,vent()); time.sleep(.05)
        play(v); t=time.time()
        while time.time()-t<4: m=min(m,vent()); time.sleep(.05)
        print(vuelta,'anuncio->video: ventana siempre visible' if m==1 else 'anuncio->video: DESAPARECE')
        stop(v); print(vuelta,'parar video, control abierto: cierra en',espera(0,12))
        v=vid(); play(v); espera(1,8); time.sleep(1.5); stop(v); k.close(); print(vuelta,'fin del envio: cierra en',espera(0,12))
        k=ctl(); v=vid(); play(v); espera(1,8); time.sleep(1.5); v[1].close(); v[2].close(); k.close(); print(vuelta,'se va sin avisar: cierra en',espera(0,12)); print('  vivo',p.poll() is None); time.sleep(1)
finally:
    p.terminate()
    try: p.wait(5)
    except Exception: p.kill(); print('no termino solo')
    web.terminate()
