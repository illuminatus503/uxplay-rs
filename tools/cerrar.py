import re,time,select
src=open('vent.py').read(); ini,_=src.split("try:\n    for vuelta",1); exec(ini)
class CM(ctypes.Structure): _fields_=[('type',ctypes.c_int),('serial',UL),('send',ctypes.c_int),('d',ctypes.c_void_p),('w',UL),('mt',UL),('fmt',ctypes.c_int),('l',ctypes.c_long*5),('pad',ctypes.c_long*24)]
X.XInternAtom.restype=UL
def idw():
    a,b=UL(),UL(); k=ctypes.POINTER(UL)(); n=ctypes.c_uint(); X.XQueryTree(D,R,ctypes.byref(a),ctypes.byref(b),ctypes.byref(k),ctypes.byref(n))
    for i in range(n.value):
        nm=ctypes.c_char_p()
        if X.XFetchName(D,UL(k[i]),ctypes.byref(nm)) and nm.value and nm.value.startswith(b'PruebaVent'): return k[i]
def cerrada(s,t=3):
    r,_,_=select.select([s],[],[],t)
    try: return bool(r) and s.recv(10)==b''
    except ConnectionResetError: return True
try:
    for i in range(6):
        k=ctl(); v=vid(); play(v); a=espera(1,8); time.sleep(1.5); w=idw()
        e=CM(); e.type=33; e.w=w; e.mt=X.XInternAtom(D,b'WM_PROTOCOLS',0); e.fmt=32; e.l[0]=X.XInternAtom(D,b'WM_DELETE_WINDOW',0)
        X.XSendEvent(D,UL(w),0,ctypes.c_long(0),ctypes.byref(e)); X.XFlush(D)
        print(i,'abre',a,'cierra',espera(0,5),'control',cerrada(k),'video',cerrada(v[1]),cerrada(v[2]),'vivo',p.poll() is None)
finally:
    p.terminate(); print('salida',p.wait(6)); web.terminate()
