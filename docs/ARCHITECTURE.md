# Architecture

uxplay-rs is an AirPlay receiver: screen mirroring, audio, and HLS video. It is a rewrite of
UxPlay 1.74 with the same behaviour towards the client, and a different internal structure.

## Crates

| Crate | Contents | Depends on |
|---|---|---|
| `playfair` | The PlayFair C code behind one safe function | – |
| `protocol` | Pure logic: HTTP/RTSP parsing, pairing, SRP, digest auth, stream decryption, packet parsing, NTP filter, RTP reordering, HLS playlists, DMAP, TXT records. No sockets, threads or clocks | `playfair` |
| `server` | Sockets and threads: control connections, mirror (TCP), audio (UDP) and timing (UDP). Talks to a player only through the `Player` trait | `protocol` |
| `discovery` | DNS-SD registration: Avahi over D-Bus, or an embedded responder when there is no Avahi | – |
| `media` | GStreamer pipelines, the player actor, the X11 hold window. Implements `Player` | `server` |
| `testclient` | A simulated iPhone, for the tests | `protocol` |
| `app` | Binary `uxplay-rs`: command line, wiring, screensaver, files (cover art, metadata, DACP) | all |

`protocol` and `server` build and test without GStreamer. The split between them exists so that
everything that parses network data is a function from bytes to values, which can be fuzzed.

## Threads

- One accept thread and one thread per control connection (12 at most, as in an Apple TV).
- Per mirroring session: one mirror thread, one audio thread, one timing thread.
- One session state machine behind a mutex. A connection thread parses a request and calls
  `handle(connection, request)`, which returns the response and never blocks on the player: the
  player downloads playlists from this same server, so waiting for it would be a deadlock.
- One player thread, and the threads that GStreamer creates.
- The accept thread wakes up once per second and ends a session when its client has been silent
  for too long.

Plain threads and blocking sockets with timeouts were chosen over an async runtime. There are at
most about 15 sockets, the player must be on its own thread in any case, and the binary and its
memory use stay smaller, which matters on a Raspberry Pi 3B.

## The player actor

The C version crashed because the main loop, the HTTP thread and the mirror thread all used,
stopped and destroyed the same global renderer. Here one thread owns every pipeline and receives
commands through a channel:

```
 control connections ──┐
 mirror / audio thread ─┼── Command ──► player thread ── owns ──► mirror, video, cover, sound,
 GStreamer bus ─────────┘                                          and a video that is being prepared
```

Only the player thread puts something on the screen, and it removes what was there first. A video
that is being prepared is invisible, may exist together with a mirror, and has a time limit.

The channel has no limit, so that nobody ever waits for the player. What clients can send often or
is large does not go through it: frames have their own path (below), a cover is kept in a slot for
one image, and many bus messages cause one wake-up.

Every mirroring stream, audio stream and HLS video has an id, and ids grow with time. If two of
them want the screen, the newer one gets it. A mirror that a video replaced comes back by itself
when the video ends and the phone still sends pictures (at the next key frame). A command that ends something names
the id that it wants to end, and is ignored if that is no longer the current one. The late
`TEARDOWN` of a mirroring session therefore cannot stop the HLS video that replaced it, whatever
the order in which the requests arrive.

Frames do not go through the channel. Starting a stream returns a feed, which contains only the
`appsrc` of its own pipeline. A feed that outlives its pipeline gets an error from GStreamer and
its data are dropped; it cannot reach the next pipeline.

## One receiver for mirroring and video

An iPhone decides what to do with a full-screen video from the features in the `/info` that it
requests inside each session, not from the DNS-SD record. (Observed with an iPhone13,2, AirPlay
980.77.1, against the C version.) So:

- The first `SETUP` of a mirroring session contains `isScreenMirroringSession = true`. From then on,
  `/info` on that connection, and only on it, does not offer AirPlay video (feature bits 0 and 4).
  The phone then keeps mirroring a web video that goes to full screen, and sends no `/play`.
- Everywhere else, and in the DNS-SD record, video is offered, so the button of YouTube works.
- A new AirPlay video connection does not stop the mirror, unlike in the C version. The player
  prepares the video in a second, hidden pipeline. When it is known to be playable it replaces the
  mirror; if it fails, the client is told and the mirror goes on.
- When the phone rotates, new codec parameters arrive in the same stream. They go to the decoder
  in the same pipeline; nothing is rebuilt.

`-hls` off, and two receivers side by side, remain possible as options.

## Ends of a stream

The sync handler of a bus puts the message in a queue of the pipeline and wakes the player thread. A streaming thread never waits for the player, so stopping a pipeline (which waits
for its streaming threads) cannot deadlock. The one question that needs an answer at once, the X11
window for a sink (`prepare-window-handle`), is answered in the bus sync handler, behind a mutex
of the window alone.

The player tells the program three things through a callback: the user closed the window, the
mirror cannot be shown (both end the session), and whether something is moving on the screen (for
the screensaver). They are handled in the main thread, so the player never waits for the server.

`TEARDOWN` with a list of streams ends those streams. `TEARDOWN` without one ends the whole session
of that connection. If the player is downloading from this server at that moment, the client means
the video (iOS 27 does this), and the video ends too; the session of another connection is never
touched.

If the video queue overflows, frames are dropped until the next key frame (at most 3 s), never one
by one. Frames that are only late are shown.

| State | Event | Result |
|---|---|---|
| Idle or Mirror | HlsPlay | the video is prepared; the screen does not change |
| preparing | it is playable | Hls; a mirror that was there stops |
| preparing | error or time limit | video discarded, client told; the mirror goes on |
| Hls | HlsStop, end, error | Idle; the hold window turns black and waits (see below) |
| Hls | MirrorStart | Mirror; the video stops |
| Mirror(a) | MirrorStart(b) | Mirror(b) |
| Mirror(a) | MirrorStop(b) | ignored |

The hold window closes when it has had nothing to show for 0.3 s without clients, 2.5 s with one
connection (usually the control connection of a mirroring session), or 8 s with more; and 25 s after
a video was asked for. The session tells the player how many connections there are, and `hold.rs`
decides. A video whose client has left without stopping it ends after 1.5 s.

`/scrub` and `/rate` can arrive before the playlists of a new video. They are for the new one: the
session keeps the position and the pause until it gives the video to the player. The old video goes
on until then, and stopping the new one also ends the old one.

## Clock

Everything uses the monotonic clock, which is also set explicitly as the clock of all pipelines.
The C version uses the wall clock, and a Raspberry Pi has no battery-backed one: it jumps when the network time
arrives. The client's times are converted to the local clock once per session (the first packet
fixes the offset, as in the C version), so audio and video share one offset.

With `-vsync no` the picture is shown at once, and the sound some time after it arrives: the margin
(`margin.rs`). It begins at 0.23 s with a mirror, and at 0.5 s in music alone, which has no picture to
follow. If a packet comes too late, there is a break, and the margin grows to what was needed plus
55 ms, at most 0.6 s (2 s in music). When the worst moment is 2.5 to 3 minutes old, the margin of a
mirror goes down, to 0.23 s at least, by playing 0.5 % faster; that of music stays at 0.5 s or more. Lost packets are waited for until 60 ms before
their moment. Each packet gets a time for the pipeline, and after the decoder `stretch.rs` makes the
samples follow these times: a few more or less in each piece, an echo in holes of up to 24 ms, and
silence in longer ones. The sound is then behind the picture by the margin, minus what the screen
needs.

## Videos

Playlists arrive from the client through the reversed connection and are served to the player from
this same server. Two repairs happen on the way:

- Only one family of codecs is offered to the player (the one with the tallest picture that the
  limits allow, H.264 if equal), so that it never changes between MPEG-TS and fragmented MP4.
- YouTube's segments begin with arbitrary MPEG-TS continuity counters. `tsdemux` takes that for a
  loss and drops key frames, so the counters are renumbered before it.

The phone follows its video through events on the reversed connection. `session.rs` sends them one at
a time, and waits up to 3 s for the answer to each. What it does was learnt from a real iPhone:

- To move a video that plays, the phone pauses it, asks for the position with `/scrub`, and pauses it
  again. A position within 1 s of the first pause, and a pause within 0.8 s of the position, belong
  to the movement: the video goes on. After a longer pause it is moved and stays paused.
- The button of the phone can change by itself, so the phone is told every 2 s whether the video
  plays or is paused.
- When a video has played to its end, the phone gets the events for the end, and then begins the next
  one. `playlistInsert` during a video keeps the new one for later. A playlist that the phone could
  not get is asked for up to three times more.
- After a video the phone often stays connected and sends all its sound here. Its connection is
  closed 4 s after it stops the video, or 15 s after the video played to its end, if there is no
  other video and no mirroring. A video whose app has gone while the phone stays connected ends
  after 4 s too.

The waits of a video were measured with `tools/carga.py`. Most of them come from downloading the same
thing twice or too much, so:

- The initial position is given to `hlsdemux2` itself as soon as it knows the playlists, before
  anything is decoded (`Video::start_there`). A seek of the pipeline is only possible when the
  start is loaded; it is the fallback, for example for a file.
- A movement to where the video already is does nothing (`Video::is_near`).
- `Buffering` measures how fast film arrives while the video waits, and needs less if it is fast.
- `start-bitrate` is the best quality for the first video, and the measured speed for the next
  ones. `connection-speed` would fix the quality for the whole video.

## Errors

- Network data can never cause a panic. Parsers return `Result`, and slices are read with checked
  accessors. `unwrap`, `expect` and `panic!` are denied by clippy outside tests.
- An error in a request gives the status code that the C version gives. An error in a stream ends
  that stream. An error in a pipeline ends that pipeline, and the client is told through
  `/playback-info` or by closing the connection. None ends the process.
- If a thread panics in spite of this, only its connection or stream ends. The player thread is
  different: if it dies, the process ends with an error, and systemd starts it again.
- Limits: 12 connections, 20 headers, 16 KiB of headers, 16 MiB per body, 32 MiB per video frame,
  bounded queues of media data, and a timeout on every blocking call.

## Dependencies

| Need | Choice | Reason |
|---|---|---|
| Media | `gstreamer` 0.25 | Official bindings |
| Crypto | RustCrypto (`aes`, `ctr`, `cbc`, `aes-gcm`, `sha2`, `md-5`), `ed25519-dalek`, `x25519-dalek`, `crypto-bigint` | Maintained, no OpenSSL. SRP-6a is written on `crypto-bigint` because Apple's variant is not in the `srp` crate |
| FairPlay | The C code of PlayFair | Obfuscated tables; a port would add risk and no benefit |
| Property lists | `plist` | Binary and XML |
| Service discovery | Avahi through `zbus`; `mdns-sd` if there is no Avahi | Two mDNS stacks on one host interfere with each other, and Avahi is there on both target systems |
| D-Bus | `zbus` | Pure Rust; also for the screensaver |
| X11 | `x11rb` | Pure Rust; no libX11 needed on a system without X11 |
| Command line | Hand-written | UxPlay options are single-dash words with optional values (`-nh`, `-vsync no`, `-pin1234`), which `clap` cannot express |
| HTTP parser | Hand-written | The protocol is RTSP and HTTP mixed on one port with a fixed set of requests; `httparse` rejects `RTSP/1.0` |

## Licence

GPL-3.0-or-later, as a derivative of UxPlay. `docs/CREDITS.md` lists the origin and licence of each
part.
