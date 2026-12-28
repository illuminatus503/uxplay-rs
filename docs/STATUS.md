# Status

Updated with each commit. "Tested" means automatic tests in this repository, with a simulated
phone.

With a real iPhone, on a PC with X11 (`xvimagesink`) and PulseAudio on PipeWire: the picture of a
mirror is fluid. Its sound had breaks. The cause is not known for certain; the margin that depends
on the network (below) was made for that, and has not been tried with the iPhone yet.

## Done and tested

| Part | How |
|---|---|
| Property lists, HTTP/RTSP, pairing, PIN (SRP), digest, FairPlay, stream decryption, NTP, packet order, playlists, DMAP, TXT records | Unit and property tests. Pairing, PIN, decryption, PlayFair and playlists are compared with vectors made by the C code (`oracle/`) |
| Control connections and sessions: mirroring, sound, music, videos, PIN, password, ports, silence, takeover, garbage | `crates/server/tests/sessions.rs`, over sockets, with a player that takes notes |
| `/info` without video inside a mirroring session, and with it elsewhere | the same |
| Mirror: every frame, rotation in the same pipeline, delay, damaged data, return after a video | `crates/media/tests/receiver.rs`, with real pipelines and a sink that takes notes |
| Sound: ALAC, AAC-ELD, synchronisation with the picture, no sound card | the same |
| Sound without `-vsync`: a margin that depends on the network, small corrections of speed, short holes that are filled | unit tests in `margin.rs` and `stretch.rs`, `sound_through_a_bad_network` in `receiver.rs`, and `tools/son.py` |
| Videos: HLS from a web server and through the reversed connection, segments with broken continuity counters, pause, early seeks, addresses that cannot be played | the same |
| Mirror → video → mirror with the commands in every order | the same (`ROUNDS=400` for longer) |
| How long the X11 window stays: 0.3 s without clients, 2.5 s with one connection, 8 s with more, 25 s for a video that loads | unit tests in `crates/media/src/hold.rs`; the number of connections, and a client that vanishes, in `sessions.rs` |
| Another video with a seek before its playlists are here; late requests after a stop; files or a live list that disappear (the client is told) | `sessions.rs` and `receiver.rs` |
| Command line, startup file, languages, files for register, key, DACP and beacon | unit tests in `crates/app` |
| Program: two receivers at once, end with SIGTERM | `crates/app/tests/program.rs` |

Tried by hand on Arch Linux:

- Announcement through Avahi, and without it, seen with `avahi-browse`. The records of
  `_raop._tcp` are the same as those of UxPlay.
- The property lists that answer `/info`, `/server-info` and each `SETUP` have the same contents as
  those of UxPlay 1.74, except the port numbers.
- The simulated phone (`crates/testclient/examples/phone.rs`) also works with UxPlay itself. It
  works with uxplay-rs over link-local IPv6 too, which is what an iPhone usually chooses.
- 400 rounds of mirror → video → mirror: no failure, memory constant at 100 MB with the test data.
- `tools/`: 215 malformed requests without a crash; a download that stops for 12 s gives a pause
  of 2 to 3 s; with 85 % of the needed speed, 31 s of video are seen in 38 s; 24 ends by SIGTERM, the
  slowest in 0.26 s.
- Sound with `-vsync no`, recorded from a PulseAudio sink that nobody hears (`tools/son.py`). One
  stall of the network at second 8 of 12, three times each; "before" is the version whose margin
  was always short in a good network:

  | The network stops for | Mirror, before | Mirror, now | Music, before | Music, now |
  |---|---|---|---|---|
  | 0 or 200 ms | no break | no break | no break | no break |
  | 300 ms | 0.13 s of silence | no break | no break | no break |
  | 500 ms | 0.33 s | 0.19 s | 0.15 s | no break |
  | 900 ms | 0.69 s | 0.56 s | 0.53 s | no break (once, 6 ms at the start) |
  | Heard after its arrival | 0.24 s | 0.37 s | 0.36 s | 1.14 s |

  In a mirror, 0.37 s goes down to 0.23 s after 2.5 to 3 minutes without stalls; that descent is
  only tested in `margin.rs`, with simulated time.

- The quality of a playlist changing while it plays, with `xvimagesink -fs` in a hidden Xwayland and
  a local network of variable speed (`tools/calidad.py`): 1080 → 360 → 720 → 1080 lines, and 480 →
  240 → 1080. 15 pictures per second of the screen show no black one, the window is the same and
  keeps its size, and the picture fills the same place. With 12 → 1.5 → 12 Mbit/s nothing stands
  still for more than 0.25 s. With 3 → 0.9 Mbit/s it does wait, up to 4.3 s each time: the piece
  that was being downloaded is too big for the network. The change itself adds nothing.
- The X11 window with `xvimagesink`, in a hidden Xwayland: `crates/media/tests/window.rs`. These 8
  tests are ignored by `check.sh`, because they need an X server; the file says how to run them.
  They measure when the window closes, that it stays between an advertisement and a video, that
  closing it ends the session, mirror, video and mirror in one window, and that the picture of the
  mirror survives a video that cannot be played.

## Done but not tested

- F11 and Alt+Return, and full screen and closing with a real window manager. The X server of the
  tests has none: they send the message that a window manager sends.
- Real sinks: `kmssink`, `alsasink`, `pipewiresink`, Wayland.
- AAC-LC and PCM sound (no client is known to send them); H.265 pictures (`-h265`).
- The cover of the music on the screen (`-ca`), `-vrtp`, `-artp`, `-f`, `-r`.
- Everything on a Raspberry Pi.

## Not available

- `-mp4` (recording) gives an error. This is a decision: the user of this version does not need it.
- `-p2p` gives an error. UxPlay also refuses it on Linux: it needs the Bonjour of macOS.
- `fairplay_v2`, which UxPlay uses for the Music program of macOS: this project adds no keys.
- Systems other than Linux.

## Differences from UxPlay

- A new video does not stop the mirror until it is known to be playable.
- A mirror that a video replaced comes back if the phone goes on sending it.
- The playlists of a video contain one family of codecs, the one with the tallest picture.
- A playlist of a video that the client does not send is left out, if it is not essential.
- `/stop` from an old session does not stop a newer video.
- A session without FairPlay (`/fp-setup`) is refused.
- Lost packets of sound are given up after a time instead of blocking the rest.
- A sound output that fails is tried again, and the picture goes on.
- Late pictures are shown, not dropped. If the decoder is more than 300 pictures behind, it
  continues at the next key frame.
- All AAC-ELD packets go to the decoder; UxPlay drops those with an unusual first byte.
- With `-vsync no`, the sound of a mirror is heard 0.36 s after its arrival at first, 0.23 s after
  some minutes of good network, and at most 0.6 s after a stall. In UxPlay it only grows.
- Music without a mirror is heard 1 s after its arrival (at most 2 s), because there is no picture
  to follow. A pause and a seek discard what is waiting, and the volume is applied after the wait,
  so neither should be slower for it; the delay of the volume has not been measured.
  The client is still told 0.25 s (`-al`), as in UxPlay, so a video or lyrics on the phone, with only
  the sound sent, would be ahead of it; this has to be tried. `-async` synchronises instead.
- Known problem: with `MALLOC_PERTURB_=165`, stopping a video right after a movement crashes in about
  one of ten cases, inside `iHD_drv_video.so` (`vaEndPicture`). Without it, never in 35 tries.
  Holding the input of the decoder before stopping does not help.
- After running out of data, a video goes on at 30 % of the buffer, when it grows no more, or with
  one second of film if the network brings 1.5 times what the film needs. UxPlay waits for 100 %.
- A video begins to load at its initial position. UxPlay loads the start first and then moves.
- A movement to less than 0.5 s from where the video is, or the same one again within 2 s, does
  nothing. In UxPlay it costs another loading.
- The quality of a video can change while it plays. It begins with the best one, as in UxPlay, or
  with what the network allowed the last time. UxPlay always stays with the best one, and stops
  if the network does not allow it.
- For the limits of `-custom`, the height of an upright video is its short side: 1080x1920 counts as
  1080. In UxPlay the limit 1080 leaves only 480x854.
- `-nofreeze` is always on.

## Compared with UxPlay 1.74

`tools/par.py` sends the same requests to both programs and compares status, headers and body:
a mirror with sound, music, the `/info` after a Bluetooth beacon, YouTube with an advertisement and a
video through `/action`, a video from the web, `-pin` with `-reg`, and `-pw`. The replies are the
same, except:

- `GET_PARAMETER volume` tells the volume that the client set. UxPlay always tells 0.
- After `playlistRemove`, `/playback-info` is empty. UxPlay still describes the removed video.
- `rate` in `/playback-info` is what the client asked for, also while the video loads after `/play`.
  UxPlay then says 0.
- UxPlay ends (assertion) if the `uuid` of `/play` has not 36 letters, or with a short line in the
  file of `-reg`. This program goes on.

The files of `-admp` are the same, byte by byte, with AAC-ELD and ALAC, with and without a limit of
packets. So are those of `-vdmp` in H.264, and what `-FPSdata` shows, with simulated pictures and a
simulated report. No report of a real iPhone has been seen.

## Next step

Try it with a real iPhone beside UxPlay (README, "Try it beside UxPlay"): mirror, rotate, open a
web video in full screen, YouTube with advertisements, back to the mirror, close the window, music.
Then the same on the Raspberry Pi.
