# Credits and licences

uxplay-rs is a derivative work of [UxPlay](https://github.com/FDH2/UxPlay) 1.74 and is distributed
under the GNU General Public License, version 3 or later (`LICENSE`).

UxPlay copyright notices:

- UxPlay: modifications Copyright (C) 2021-24 F. Duncanh, and contributors (GPL-3.0-or-later)
- RPiPlay: Copyright (C) 2019 Florian Draschbacher (GPL-3.0-or-later)

Origin of the ported parts, with the licence stated in each source file or directory:

| Part | Origin | Licence |
|---|---|---|
| `crates/playfair/csrc` (unmodified C) | `lib/playfair`, by EstebanKubata | GPL-3.0 (`csrc/LICENSE.md`) |
| RAOP, pairing, HTTP server, reorder buffer (`crates/protocol`, `crates/server`) | `lib/*.c`, from ShairPlay by Juho Vähä-Herttua, RPiPlay and UxPlay | LGPL-2.1-or-later, used here under GPL-3.0-or-later |
| Mirror stream and NTP | `lib/raop_rtp_mirror.c`, `lib/raop_ntp.c`, by dsafa22, Florian Draschbacher, F. Duncanh | LGPL-2.1-or-later / GPL-3.0 |
| HLS playlists and requests | `lib/airplay_video.c`, `lib/http_handlers.h`, `lib/fcup_request.h`, by F. Duncanh, with values from apsdk-public | LGPL-2.1-or-later / GPL-3.0 |
| SRP-6a, Apple variant (rewritten) | `lib/srp.c`, by Tom Cocagne, changes by F. Duncanh | MIT |
| Players (`crates/media`) | `renderers/*.c` | GPL-3.0 |

Not used: `lib/llhttp` (MIT), `lib/mdnsd` (LGPL-2.1-or-later, by kgbook),
`lib/fairplay_v2` (LGPL-2.1-or-later, by Omar Roth).
