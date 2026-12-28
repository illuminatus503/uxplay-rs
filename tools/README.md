# Tests by hand with a running binary

They come from the work on the C version, so the same test can be run on both. They need Python 3 and
a folder with: a link `uxplay-NAME` to each binary, these scripts, and `hls/` with `m.m3u8`,
`s00.ts`, `s01.ts`... (4 s each, some 3.5 Mbit/s) and `ok.mp4`. The binary shows nothing with
`VS="fakesink sync=true"`; without `sync=true` there are stops that are not real.

| Script | What it does |
|---|---|
| `red.py ./uxplay-NAME PORT` | Malformed data, second `/reverse`, old `/stop`, early seek. `ok.mp4` is served by `python3 -m http.server 8831` in `hls/`. Its test 647 leaves out FairPlay, which uxplay-rs demands: there it always fails, and `ports_are_free_after_a_broken_stream` tests the same |
| `lento.py`, then `rec.py NAME PORT corte` or `justo` | A download that stops for 12 s, or has 85 % of the needed speed |
| `vent.py ./uxplay-NAME` | How long the window stays, with `xvimagesink` on the X server `:9`: 2.5 s after a stop with the control connection open, 0.5 s without clients, 1.6 s if the client vanishes |
| `cerrar.py ./uxplay-NAME` | Closes that window six times during a video: all connections must end, and the program must go on. It needs `vent.py` |
| `cambio.py NAME PORT` | As YouTube on an iPhone: another video, with a seek to 20 s before its playlists are here (some 25 s must be reached), and then a web server that only answers 404. It needs `red.py`, and in `hls/` 60 s in pieces of 6 s with the same list as `m.m3u8` and `l.m3u8` |
| `par.py UXPLAY ./BINARY [CASE...]` | The same requests to the C version and to this one, and the replies that differ. Cases: `mirror music beacon video pin password`. It needs `hls/m.m3u8` |
| `pictures ADDRESS:PORT` (an example of `testclient`) | Some pictures and a report, to try `-vdmp` and `-FPSdata` on both programs |
| `son.py ./BINARY PORT SECONDS STALL_MS LOSS EVERY` | Sound through a bad network: breaks, clicks and delay of what a speaker would play. It makes its own PulseAudio sink, and needs `stalls` (an example of `testclient`) and `crates/media/tests/data/tone.eld`. With `SOUND=tone.alac` it is music: see the script |
| `carga.py ./BINARY PORT MBIT RTT_MS [START]` | How long a video needs to move after `/play` and after each seek, through a network with that speed and latency, and which qualities were loaded. `hls/` needs 90 s in several qualities: see below |
| `calidad.py ./BINARY PORT DISPLAY [MBIT:SECONDS...]` | Changes of quality while a video plays, in a real window on a hidden X server: black or still pictures, and the size of the window. It needs `ffmpeg` and the `hls/` of `carga.py` |
| `term.py` | SIGTERM at any moment, also just after `/play` |

The qualities for `carga.py`, in pieces of 5 s:

```sh
echo '#EXTM3U' > master.m3u8
for v in "144 256 290" "240 426 600" "360 640 1100" "480 854 1700" "720 1280 3000" "1080 1920 5200"
do
    set -- $v
    ffmpeg -f lavfi -i "testsrc2=s=$2x$1:r=30,noise=alls=14:allf=t" -f lavfi -i sine=440 -t 90 \
        -c:v libx264 -preset superfast -pix_fmt yuv420p -b:v ${3}k -minrate ${3}k -maxrate ${3}k \
        -bufsize $(($3 * 2))k -g 150 -keyint_min 150 -sc_threshold 0 -c:a aac -b:a 128k \
        -f hls -hls_time 5 -hls_playlist_type vod -hls_segment_filename "p$1_%02d.ts" p$1.m3u8
    echo "#EXT-X-STREAM-INF:BANDWIDTH=$((($3 + 150) * 1100)),RESOLUTION=$2x$1,FRAME-RATE=30,CODECS=\"avc1.640028,mp4a.40.2\"" >> master.m3u8
    echo p$1.m3u8 >> master.m3u8
done
```
