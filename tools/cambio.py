# cambio.py VERSION PUERTO: listas entregadas por el cliente (como YouTube) tras un salto, y errores HLS sin fin
import sys,threading,http.server
V,PT=sys.argv[1:3]; SP=int(PT)+50
s=open('red.py').read(); s=s[:s.index("abre()\nfor nom")]; sys.argv=['','./uxplay-'+V,PT]; exec(s)
roto=False; pedidas=0
class S(http.server.SimpleHTTPRequestHandler):
    def __init__(s,*a): super().__init__(*a,directory='hls')
    def do_GET(s):
        global pedidas
        pedidas+=1
        if roto: s.send_error(404)
        else: super().do_GET()
    def log_message(s,*a): pass
threading.Thread(target=http.server.ThreadingHTTPServer(('127.0.0.1',SP),S).serve_forever,daemon=True).start()
def accion(a,h,u,d): return a.r('POST','/action',bp({'type':'unhandledURLResponse','params':{'FCUP_Response_URL':u,'FCUP_Response_Data':d,'FCUP_Response_StatusCode':200,'FCUP_Response_RequestID':1}}),{**h,'Content-Type':BIN},'HTTP/1.1')[0]
abre()
try:
    h=H(); e=C(); e.r('POST','/reverse',h={**h,'Upgrade':'PTTH/1.0','Connection':'Upgrade','X-Apple-Purpose':'event'},v='HTTP/1.1'); a=C(); a.c.settimeout(15)
    play(a,h,**{'Content-Location':f'http://127.0.0.1:{SP}/m.m3u8'}); time.sleep(4); print(V,'viejo en marcha',pos(a,h))
    play(a,h,**{'Content-Location':'mlhls://localhost/master.m3u8','clientProcName':'YouTube'})
    a.r('POST','/rate?value=1.000000',h=h,v='HTTP/1.1'); a.r('POST','/scrub?position=20.000000',h=h,v='HTTP/1.1')
    m='#EXTM3U\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-STREAM-INF:BANDWIDTH=4200000,CODECS="avc1.42c01f,mp4a.40.2",RESOLUTION=1280x720\nmlhls://localhost/itag/231/mediadata.m3u8\n'
    print(V,'listas',accion(a,h,'mlhls://localhost/master.m3u8',m.encode()),accion(a,h,'mlhls://localhost/itag/231/mediadata.m3u8',open('hls/l.m3u8').read().replace('s0',f'http://127.0.0.1:{SP}/s0').replace('s1',f'http://127.0.0.1:{SP}/s1').encode()))
    time.sleep(6); x=pos(a,h); print(V,'nuevo tras el salto a 20 s va por',x,'BIEN' if x and x>=20 else 'MAL')
    h=H(); a=C(); a.c.settimeout(15); play(a,h,**{'Content-Location':f'http://127.0.0.1:{SP}/m.m3u8'}); time.sleep(4); y=pos(a,h); roto=True; n0=pedidas; log.flush(); t0=os.path.getsize(log.name)
    a.r('POST','/scrub?position=50.000000',h=h,v='HTTP/1.1'); time.sleep(10); n1=pedidas; time.sleep(4)
    print(V,'servidor roto en',y,': peticiones en 10 s',n1-n0,'| siguientes 4 s',pedidas-n1,'| registro KB',(os.path.getsize(log.name)-t0)//1024,'| vivo',p.poll() is None)
finally: print(V,'fin',cierra())
