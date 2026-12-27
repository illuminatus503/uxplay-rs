# salto.py VERSION PORT: an iPhone moves a video that plays (pause, position, pause) and waits until it is told that it plays
import sys
V,PT=sys.argv[1:3]
s=open('anuncio.py').read(); s=s[s.index('import sys'):s.index("    for n in ('anuncio 1'")]
s+='''    play(a,h,uuid=str(uuid.uuid4()),**{'Content-Location':f'http://127.0.0.1:{SP}/m.m3u8'}); time.sleep(4); print(V,'antes',pos(a,h))
    v=lambda x:a.r('POST',f'/rate?value={x}',h=h,v='HTTP/1.1')
    def avisos():
        l=[]
        while not av.empty(): l.append(av.get())
        return l
    for d in (30.0,10.0):
        avisos(); v(0.0); time.sleep(.3); a.r('POST',f'/scrub?position={d}',h=h,v='HTTP/1.1'); time.sleep(.05); v(0.0); t=time.time(); y=None
        while time.time()-t<8 and not (y and y>d+.2): time.sleep(.1); y=pos(a,h)
        print(V,'salto a',d,'-> se mueve a los %.1f s'%(time.time()-t),y,avisos(),'BIEN' if y and y>d+.2 else 'MAL: PARADO')
    avisos(); time.sleep(5); print(V,'repite el aviso',avisos())
    avisos(); a.r('POST','/scrub?position=20.0',h=h,v='HTTP/1.1'); time.sleep(.03); v(0.0); time.sleep(2.5); y=pos(a,h); print(V,'salto sin pausa previa',y,avisos(),'BIEN' if y>21 else 'MAL: PARADO')
    v(0.0); time.sleep(3); x=pos(a,h); time.sleep(1); y=pos(a,h); print(V,'pausa normal',x,y,avisos(),'BIEN' if x==y else 'MAL')
    a.r('POST','/scrub?position=40.0',h=h,v='HTTP/1.1'); time.sleep(2); y=pos(a,h); print(V,'salto en pausa',y,'BIEN' if y==40 else 'MAL'); v(1.0); time.sleep(2); y=pos(a,h); print(V,'play',y,'BIEN' if y>40 else 'MAL')
finally: print(V,'fin',cierra())
'''
exec(s)
