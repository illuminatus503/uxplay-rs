# soltar.py VERSION PORT: after a video the phone is disconnected, and the receiver disappears from the network for a moment
import sys,threading
V,PT=sys.argv[1:3]; s=open('red.py').read(); s=s[:s.index("abre()\nfor nom")]; sys.argv=['','./uxplay-'+V,PT]; exec(s)
abre(); N='PruebaRed'+V
b=subprocess.Popen(['avahi-browse','-p','_airplay._tcp'],stdout=subprocess.PIPE,text=True); T0=time.time()
def mira():
    for l in b.stdout:
        if N in l and 'IPv4' in l: print('  red %.1f s'%(time.time()-T0),'aparece' if l[0]=='+' else 'desaparece',l.split(';')[1],flush=True)
threading.Thread(target=mira,daemon=True).start()
try:
    k=C(); u=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); u.bind(('127.0.0.1',0))
    print('SETUP',k.r('SETUP','rtsp://x/1',bp({'eiv':b'1'*16,'ekey':b'2'*72,'deviceID':'AA:BB:CC:DD:EE:FF','model':'iPhone','name':'x','timingProtocol':'NTP','timingPort':u.getsockname()[1]}),{'Content-Type':BIN})[0])
    h=H(); a=C(); a.c.settimeout(10); play(a,h,**{'Content-Location':'http://127.0.0.1:9/x.mp4'}); time.sleep(.3); a.r('POST','/stop',h=h,v='HTTP/1.1'); print('  stop %.1f s'%(time.time()-T0)); a.c.close()
    k.c.settimeout(12)
    try: r=k.c.recv(10)
    except Exception as e: r=type(e).__name__
    print('  conexion del movil cerrada %.1f s'%(time.time()-T0),r); time.sleep(7); print('vivo',p.poll() is None)
finally: b.kill(); print('fin',cierra())
