# Differences from UxPlay

Compared with UxPlay 1.74. The options that differ are in the [README](../README.md#options).

## Behaviour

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
- With `-vsync no`, the sound of a mirror is heard 0.23 s after its arrival, and at most
  0.6 s for some minutes after a stall. In UxPlay it only grows.
- Music without a mirror is heard 0.5 s after its arrival (at most 2 s), because there is no picture
  to follow. A pause and a seek discard what is waiting, and the volume is applied after the wait,
  so neither should be slower for it; the delay of the volume has not been measured.
  The client is still told 0.25 s (`-al`), as in UxPlay, so a video or lyrics on the phone, with only
  the sound sent, would be ahead of it; this has to be tried. `-async` synchronises instead.
- `playlistInsert` works: it begins the video, or keeps it until the current one ends. UxPlay does not
  implement it.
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

## Replies to the client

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
