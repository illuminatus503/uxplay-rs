# uxplay-rs

An AirPlay receiver for Linux: it shows the screen of an iPhone, iPad or Mac, plays its music, and
plays videos that apps like YouTube send. It is a rewrite in Rust of
[UxPlay](https://github.com/FDH2/UxPlay) 1.74, with the same command line.

What changes for the user:

- A video does not stop the mirror until it is known to be playable, and the mirror comes back after
  it if the phone goes on sending it.
- The quality of a video follows the network, instead of stopping.
- With `-vsync no`, the delay of the sound goes down again after a bad moment of the network.
- Damaged data end a connection or a stream, not the program.

| Document | Contents |
|---|---|
| [docs/STATUS.md](docs/STATUS.md) | What is tested, what is not, known problems |
| [docs/DIFFERENCES.md](docs/DIFFERENCES.md) | Every difference from UxPlay |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | The design and its reasons |
| [tools/README.md](tools/README.md) | Tests by hand |

## Build

Rust 1.92 or later, a C compiler (for PlayFair), pkg-config and the development files of GStreamer
1.20 or later with its base plugins.

    cargo build --release --locked     # target/release/uxplay-rs
    ./check.sh                         # formatting, lints and all tests

The tests use the ports 7300 to 7399 of 127.0.0.1, show nothing on the screen, and need the
GStreamer elements `x264enc`, `avenc_aac` and `hlssink2`. `ROUNDS=400 cargo test -p uxplay-media
--test receiver mirror_video` repeats the change between mirror and video as often as wanted.

To run it, GStreamer needs the plugins "base", "good", "bad" and "libav".

## Install

On Arch Linux, from this folder:

    cd dist && makepkg -si

On other systems, after the build:

    sudo install -Dm755 target/release/uxplay-rs /usr/local/bin/uxplay-rs

Then it can be started by hand:

    uxplay-rs -n "Living room" -nh -p 7000 -vs xvimagesink -fs -vsync no -hls

or with the desktop, as a user service. Look first at the options in the file, and at the path of the
program if it is not in `/usr/bin`:

    mkdir -p ~/.config/systemd/user
    cp dist/uxplay-rs.service ~/.config/systemd/user/
    systemctl --user daemon-reload
    systemctl --user enable --now uxplay-rs
    journalctl --user -u uxplay-rs -f      # its messages

Without `-hls` there is mirroring and music, but the videos of YouTube are not accepted.

### Firewall

With `-p N`, the ports N, N+1 and N+2 must be open for TCP and UDP, and UDP 5353 for the
announcement. With `ufw`, `-p 7000` and a home network 192.168.1.0/24:

    sudo ufw allow from 192.168.1.0/24 to any port 7000:7002 proto tcp
    sudo ufw allow from 192.168.1.0/24 to any port 7000:7002 proto udp
    sudo ufw allow 5353/udp

An iPhone usually connects through link-local IPv6. If IPv6 is filtered too, repeat the first two
with `from fe80::/10`.

## Try it beside UxPlay

Nothing has to be stopped or installed. It needs its own name, device id and ports:

    target/release/uxplay-rs -n "Prueba Rust" -nh -m 02:00:00:00:73:01 -p 7300 \
        -vs xvimagesink -fs -vsync no -hls -custom "AVC:1080;HEVC:0;VP9:0;AV1:0"

Its ports, here 7300 to 7302, must be open in the firewall. Ctrl+C ends it. Remember that
`~/.uxplayrc` is read here too; `-rc FILE` uses another file.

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

`-d` writes more: each request of the client, and every 10 s how the network and the sound are
doing. It contains no names, titles or addresses of videos. `RUST_LOG` can choose the messages in detail, for example `RUST_LOG=uxplay_server=debug`.

## Problems

| What happens | What to look at |
|---|---|
| The phone does not see the receiver | Both must be in the same network, not a guest one. UDP 5353 must be open. The program says "announced through Avahi" or "announced without Avahi" when it is ready |
| The phone sees it and does not connect | The three ports in the firewall, for TCP and UDP, also for IPv6. Use `-p N`, so that they are always the same |
| It fails with a VPN on the phone | The VPN must allow the local network, or be off |
| YouTube does not send its video | `-hls` is missing |
| A web video stays inside the mirror | It is intended: a phone that is mirroring goes on mirroring. Without the mirror, the AirPlay button of the video sends it |
| A video with DRM (Netflix and others) is black or fails | It does not work, and will not |
| The phone keeps the receiver chosen after a video | The phone decides it. This program closes the connection some seconds after the video; to change the choice, use the AirPlay menu of the phone |
| The sound of a mirror breaks | Look with `-d` at the network. After a stall the margin grows by itself |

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
