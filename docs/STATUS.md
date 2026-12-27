# Status

Updated with each commit. "Tested" means automatic tests in this repository; nothing has been
tried with a real client yet unless it says so.

| Part | State |
|---|---|
| Workspace, `check.sh`, design | done |
| `protocol`: HTTP/RTSP, property lists, pairing, PIN (SRP), digest, FairPlay, mirror and audio streams, NTP, HLS playlists, DMAP, TXT records | done and tested; pairing, PIN, stream decryption, PlayFair and playlists are compared with the C code (`oracle/`) |
| `server`, `discovery`, `media`, `app` | not started |

Next step: `server`, then mirroring video from end to end.
