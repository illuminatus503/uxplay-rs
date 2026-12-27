# servidor HLS con red simulada: /corte/ = un corte de 12 s en el segmento 2; /justo/ = 85% de lo necesario
import http.server,os,time
T=time.time(); YA=set()
class S(http.server.BaseHTTPRequestHandler):
    protocol_version='HTTP/1.1'
    def log_message(s,*a): pass
    def do_GET(s):
        _,m,f=s.path.split('?')[0].split('/')[:3]; d=open('hls/'+os.path.basename(f),'rb').read(); s.send_response(200); s.send_header('Content-Length',str(len(d))); s.send_header('Content-Type','video/mp2t' if f.endswith('ts') else 'application/vnd.apple.mpegurl'); s.end_headers()
        print(round(time.time()-T,1),m,f,s.headers.get('Range'),flush=True); v=3000000 if m.startswith('corte') else 390000
        if m.startswith('corte') and f=='s02.ts' and m not in YA: YA.add(m); s.wfile.write(d[:len(d)//3]); time.sleep(12); d=d[len(d)//3:]
        try:
            for i in range(0,len(d),32768): s.wfile.write(d[i:i+32768]); time.sleep(32768/v if f.endswith('ts') else 0)
        except Exception as e: print(round(time.time()-T,1),f,'ERR',e,flush=True)
http.server.ThreadingHTTPServer(('127.0.0.1',8833),S).serve_forever()
