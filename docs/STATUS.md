# Status

Updated with each commit. "Tested" means automatic tests in this repository, with a simulated
phone.

The differences from UxPlay are in [DIFFERENCES.md](DIFFERENCES.md).

## With a real iPhone

On a PC with Arch Linux, X11 (`xvimagesink`) and PulseAudio on PipeWire, where it is the receiver of
every day, with `-vsync no`:

- The picture of a mirror is fluid. Its sound had breaks in the first versions. Then an hour of a
  mirror by Wi-Fi had none. The longest silence of the network was about 0.2 s, and the sound was
  heard 0.23 s after its arrival. For this reason a mirror begins with this margin; 0.36 s was tried
  and only made the sound later.
- YouTube: after a movement the video goes on, and the button of the phone is right.
- After a video, the iPhone keeps this receiver chosen until its user chooses another one. This
  program closes the connection of the phone after 4 s, so that its sound does not stay here, but
  that does not change the choice. Not announcing the receiver for 4 s did not either, and was
  removed.

Not confirmed yet: how fast YouTube loads and with which quality, upright videos (Shorts), and music
without a mirror.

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
- Stalls of the network with `-vsync no`: `tools/son.py`, and `margin.rs` with simulated time. The
  first stall of more than 0.2 s in a mirror, or 0.5 s in music, is heard; the same again is not.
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

## Known problems

- With `MALLOC_PERTURB_=165`, stopping a video right after a movement crashes in about
  one of ten cases, inside `iHD_drv_video.so` (`vaEndPicture`). Without it, never in 35 tries.
  Holding the input of the decoder before stopping does not help.

## Next steps

1. Confirm with the iPhone what is missing above.
2. Try it on a Raspberry Pi (README, "Raspberry Pi 3B").
