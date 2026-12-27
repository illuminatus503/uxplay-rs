import sys
s=open('red.py').read(); s=s[:s.index("abre()\nfor nom")].replace("'-hls']","'-hls','-d']"); V,PT,M=sys.argv[1:4]; sys.argv=['','./uxplay-'+V,PT]; exec(s); tag=V+M
abre(); h=H(); a=C(); a.c.settimeout(20); play(a,h,**{'Content-Location':'http://127.0.0.1:8833/%s/m.m3u8'%(M+V)}); L=[]
for i in range(38):
    time.sleep(1); L.append(pos(a,h) or 0)
atras=max([L[i]-min(L[i:]) for i in range(len(L))]); quieto=mx=0
for i in range(1,len(L)): quieto=quieto+1 if L[i]<=L[i-1]+.2 else 0; mx=max(mx,quieto)
print(f'{V:6} red={M:5} a los 38 s va por {L[-1]:5} | parada mas larga {mx:2} s | mayor salto atras {atras:.1f} |',' '.join(str(int(x)) for x in L),flush=True); cierra()
