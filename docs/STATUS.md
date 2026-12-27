# Status

Updated with each commit. "Tested" means automatic tests in this repository, with a simulated
phone. **Nothing has been tried with a real iPhone, on a real screen or with a real loudspeaker.**

## Done and tested

| Part | How |
|---|---|
| Property lists, HTTP/RTSP, pairing, PIN (SRP), digest, FairPlay, stream decryption, NTP, packet order, playlists, DMAP, TXT records | Unit and property tests. Pairing, PIN, decryption, PlayFair and playlists are compared with vectors made by the C code (`oracle/`) |
| Control connections and sessions: mirroring, sound, music, videos, PIN, password, ports, silence, takeover, garbage | `crates/server/tests/sessions.rs`, over sockets, with a player that takes notes |
| `/info` without video inside a mirroring session, and with it elsewhere | the same |
| Mirror: every frame, rotation in the same pipeline, delay, damaged data, return after a video | `crates/media/tests/receiver.rs`, with real pipelines and a sink that takes notes |
| Sound: ALAC, AAC-ELD, synchronisation with the picture, no sound card | the same |
| Videos: HLS from a web server and through the reversed connection, segments with broken continuity counters, pause, early seeks, addresses that cannot be played | the same |
| Mirror → video → mirror with the commands in every order | the same (`ROUNDS=400` for longer) |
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

## Done but not tested

- The X11 window: black between videos, full screen, F11 and Alt+Return, closing it. There is no
  virtual X server here, and the real screen was in use.
- A video that is prepared behind a mirror in the same X11 window (`Output::ScreenLater`). The tests
  use other sinks, which take the path through `Output::Nowhere`. Look first at whether the picture
  of the mirror survives a video that cannot be played.
- Real sinks: `xvimagesink`, `kmssink`, `alsasink`, `pipewiresink`, Wayland.
- AAC-LC and PCM sound (no client is known to send them); H.265 pictures (`-h265`).
- The cover of the music on the screen (`-ca`), `-vrtp`, `-artp`, `-f`, `-r`.
- Everything on a Raspberry Pi.

## Not available

- `-mp4` (recording), `-vdmp`, `-admp` (dumps), `-FPSdata`, `-p2p` (macOS): they give an error.
- `fairplay_v2`, which UxPlay uses for the Music program of macOS.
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
- After running out of data, a video goes on at 30 % of the buffer or when it grows no more.
- `-nofreeze` is always on.

## Next step

Try it with a real iPhone beside UxPlay (README, "Try it beside UxPlay"): mirror, rotate, open a
web video in full screen, YouTube with advertisements, back to the mirror, close the window, music.
Then the same on the Raspberry Pi.
