# Tests by hand with a running binary

They come from the work on the C version, so the same test can be run on both. They need Python 3 and
a folder with: a link `uxplay-NAME` to each binary, these scripts, and `hls/` with `m.m3u8`,
`s00.ts`, `s01.ts`... (4 s each, some 3.5 Mbit/s) and `ok.mp4`. The binary shows nothing with
`VS="fakesink sync=true"`; without `sync=true` there are stops that are not real.

| Script | What it does |
|---|---|
| `red.py ./uxplay-NAME PORT` | Malformed data, second `/reverse`, old `/stop`, early seek. `ok.mp4` is served by `python3 -m http.server 8831` in `hls/`. Its test 647 leaves out FairPlay, which uxplay-rs demands: there it always fails, and `ports_are_free_after_a_broken_stream` tests the same |
| `lento.py`, then `rec.py NAME PORT corte` or `justo` | A download that stops for 12 s, or has 85 % of the needed speed |
| `term.py` | SIGTERM at any moment, also just after `/play` |
