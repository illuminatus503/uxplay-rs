import subprocess,time,sys,os
sys.argv=['x','./uxplay-rs','7340']; src=open('red.py').read(); src=src[:src.index("abre()\nfor nom")]; exec(src)
worst=0; bad=0
for i in range(24):
    log=open('/dev/null','w'); p=subprocess.Popen([B,'-n','PruebaTerm','-nh','-m','02:00:00:00:73:77','-p',str(P),'-vs','fakesink sync=true','-as','0','-hls'],stdout=log,stderr=log)
    if i%4==0: time.sleep(.005*i)
    else:
        for _ in range(200):
            try: c=C(); break
            except OSError: time.sleep(.02)
        play(c,H(),['ok.mp4','missing'][i%2]); time.sleep(.03*(i%8))
        if i%4==3: play(c,H())
    t=time.time(); p.terminate()
    try: r=p.wait(8)
    except Exception: r='hang'; p.kill()
    d=time.time()-t; worst=max(worst,d); bad+= r not in (0,-15)
    if r!=0: print(i,r)
print('worst stop %.2f s, bad %d'%(worst,bad))
