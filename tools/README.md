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
| `son.py ./BINARY PORT SECONDS STALL_MS LOSS EVERY` | Sound through a bad network: breaks, clicks and delay of what a speaker would play. It makes its own PulseAudio sink, and needs `stalls` (an example of `testclient`) and `crates/media/tests/data/tone.eld` |
| `term.py` | SIGTERM at any moment, also just after `/play` |
