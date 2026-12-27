# anuncio.py VERSION PORT: two advertisements that play to their end and then the video, like YouTube: the phone waits until it is told
import sys,threading,http.server,plistlib,re,queue
V,PT=sys.argv[1:3]; SP=int(PT)+50
s=open('red.py').read(); s=s[:s.index("abre()\nfor nom")]; sys.argv=['','./uxplay-'+V,PT]; exec(s)
class S(http.server.SimpleHTTPRequestHandler):
    def __init__(s,*a): super().__init__(*a,directory='hls')
    def log_message(s,*a): pass
threading.Thread(target=http.server.ThreadingHTTPServer(('127.0.0.1',SP),S).serve_forever,daemon=True).start()
av=queue.Queue()
def escucha(e):
    d=b''; e.c.settimeout(None)
    while 1:
        try: x=e.c.recv(65536)
        except OSError: return
        if not x: av.put('CERRADO'); return
        d+=x
        while b'\r\n\r\n' in d:
            q,r=d.split(b'\r\n\r\n',1); L=re.search(rb'(?i)content-length: *(\d+)',q); L=int(L[1]) if L else 0
            if len(r)<L: break
            b,d=r[:L],r[L:]
            if q.startswith(b'POST'):
                e.c.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n'); p_=plistlib.loads(b); av.put(p_.get('type') if p_.get('type')!='unhandledURLRequest' else 'lista') if p_.get('type') else av.put(p_['state'])
abre()
try:
    h=H(); e=C(); e.r('POST','/reverse',h={**h,'Upgrade':'PTTH/1.0','Connection':'Upgrade','X-Apple-Purpose':'event'},v='HTTP/1.1'); threading.Thread(target=escucha,args=(e,),daemon=True).start(); a=C(); a.c.settimeout(15)
    for n in ('anuncio 1','anuncio 2'):
        play(a,h,uuid=n,**{'Content-Location':f'http://127.0.0.1:{SP}/m.m3u8','Start-Position-Seconds':54.0}); t=time.time(); vistos=[]; ok=False
        while time.time()-t<18:
            try: x=av.get(timeout=.7); vistos.append(x)
            except queue.Empty: pass
            try: u=pos(a,h)
            except Exception as ex: vistos.append('conexion '+type(ex).__name__); break
            if 'currentItemChanged' in vistos and 'itemPlayedToEnd' in vistos: ok=True; break
        print(V,n,'termina a los %.1f s'%(time.time()-t),'avisado' if ok else 'MAL: SIN AVISO',vistos[:9],'posicion',u if ok else None)
        if not ok: break
        print('   quitar',a.r('POST','/action',bp({'type':'playlistRemove','params':{'item':{'uuid':n}}}),{**h,'Content-Type':BIN},'HTTP/1.1')[0])
    if ok:
        t=time.time(); play(a,h,uuid='video',**{'Content-Location':f'http://127.0.0.1:{SP}/m.m3u8'}); y=None
        while time.time()-t<12 and not (y and y>.3): time.sleep(.2); y=pos(a,h)
        time.sleep(2); z=pos(a,h); print(V,'video en marcha a los %.1f s'%(time.time()-t-2),z,'BIEN' if z and z>y else 'MAL')
finally: print(V,'fin',cierra())
