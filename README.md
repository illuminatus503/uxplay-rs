# uxplay-rs

An AirPlay receiver for Linux: it shows the screen of an iPhone, iPad or Mac, plays its music, and
plays videos that apps like YouTube send. It is a rewrite in Rust of
[UxPlay](https://github.com/FDH2/UxPlay) 1.74, with the same command line.

Its state, including what has never been tried with a real phone, is in
[docs/STATUS.md](docs/STATUS.md). The design is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Build

Rust 1.92 or later, a C compiler (for PlayFair), pkg-config and the development files of GStreamer
1.20 or later with its base plugins.

    cargo build --release --locked     # target/release/uxplay-rs
    ./check.sh                         # formatting, lints and all tests

The tests use the ports 7300 to 7399 of 127.0.0.1, show nothing on the screen, and need the
GStreamer elements `x264enc`, `avenc_aac` and `hlssink2`. `ROUNDS=400 cargo test -p uxplay-media
--test receiver mirror_video` repeats the change between mirror and video as often as wanted.

To run it, GStreamer needs the plugins "base", "good", "bad" and "libav".

## Try it beside UxPlay

Nothing has to be stopped or installed. It needs its own name, device id and ports:

    target/release/uxplay-rs -n "Prueba Rust" -nh -m 02:00:00:00:73:01 -p 7300 \
        -vs xvimagesink -fs -vsync no -hls -custom "AVC:1080;HEVC:0;VP9:0;AV1:0"

With `-p N` the ports N, N+1 and N+2 must be open in the firewall, for TCP and UDP. Ctrl+C ends it.
`-d` writes more to the terminal: each request of the client, and every 10 s how the network and the
sound are doing. It contains no names, titles or addresses of videos. Remember that `~/.uxplayrc` is read here too; `-rc FILE` uses
another file.

Two receivers can run at the same time, but both cannot use the full screen at once.

## Options

`uxplay-rs -h` lists them. Differences from UxPlay:

| Option | Difference |
|---|---|
| `-mp4`, `-p2p` | Not available: they give an error. UxPlay has `-p2p` only on macOS |
| `-nofreeze` | Accepted. It is always so: a lost client never leaves its last picture |
| `-fs` | With `ximagesink` and `xvimagesink`, the program makes the window. For a Wayland sink it sets the property of the sink |
| `-vsync`, `-async` with a delay | In milliseconds, below 1000 |
| `-pw`, `-pin`, `-key`, `-reg` | As in UxPlay. The files have the same format |

`RUST_LOG` can choose the messages in detail, for example `RUST_LOG=uxplay_server=debug`.

## Raspberry Pi 3B (not tried yet)

For 64-bit Raspberry Pi OS Lite, without X11:

    sudo apt install gstreamer1.0-plugins-{base,good,bad} gstreamer1.0-libav gstreamer1.0-alsa \
        libgstreamer-plugins-base1.0-dev pkg-config gcc avahi-daemon
    uxplay-rs -n Sala -nh -p 7000 -vs kmssink -fs -v4l2 -bt709 -srgb no -vsync no -hls -rpi 3

- Compile it on another computer if possible: 1 GB of memory is little for it. With
  `CARGO_BUILD_JOBS=1` it should be enough together with swap. For cross-compilation, the linker and
  the GStreamer files of arm64 are needed (`PKG_CONFIG_SYSROOT_DIR`).
- The user must be in the groups `video`, `render` and `audio`.
- `kmssink` cannot share the screen: a video that arrives while the phone is mirroring is first
  tested without being shown, and then replaces the mirror. There is no black window between
  videos, because there is no desktop to hide.
- `-bt709` is only needed if the picture stays black or the decoder refuses the colours.
- `-rpi 3` limits videos to 1080p at 30 frames per second and 720p at 60.

## Licence and origin

GPL-3.0-or-later. This is a derivative of UxPlay and of the projects from which it comes; see
[docs/CREDITS.md](docs/CREDITS.md). FairPlay is handled by the C code of PlayFair, unchanged. It
serves only for the keys of a mirroring session: videos protected with DRM do not work, and will not.
