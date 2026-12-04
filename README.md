<br />
<div align="center">

# Gateway

A MITM Proxy tool for Minecraft: Bedrock written in rust

[![rust][rust_badge_url]][rust_url]
[![protocol][protocol_badge_url]][protocol_url]
[![license][license_badge_url]][license_url]

</div>

<!-- BADGES -->

[protocol_badge_url]: https://img.shields.io/badge/protocol-v2225-white?style=flat-square
[protocol_url]: https://github.com/Mojang/bedrock-protocol-docs
[rust_badge_url]: https://img.shields.io/badge/rust-2024-%23D34516?style=flat-square&logo=rust&logoColor=%23D34516&labelColor=white
[rust_url]: https://rust-lang.org/
[license_badge_url]: https://img.shields.io/github/license/bedrock-crustaceans/gateway?style=flat-square
[license_url]: LICENSE

<!-- BADGES -->
## Usage

1. Pick a login mode in the toolbar.
   - **Offline login**: run the target with authentication off (Chorus: `authentication = false` under `[server]` in `chorus.toml`, vanilla: `online-mode=false`). Gateway re-signs the client login with its own key.
   - **Xbox Live login**: works against servers that require authentication. Gateway signs in to Microsoft with the device code flow (a code and link are shown above the packet table and printed to the console), then logs in upstream as that account. The refresh token is cached in `%APPDATA%\gateway\microsoft.json` (`$XDG_CONFIG_HOME/gateway` or `~/.config/gateway` elsewhere), so later runs do not prompt. Delete that file to sign out. The client's own account is not used upstream.
2. `cargo run`, set the proxy bind address and the target server address, then press play.
3. Connect your client to the proxy address. Packets show up in both directions; click one to inspect it.

### Decode failures and disconnects

- A packet that fails to decode is still listed in red as `DECODE FAILED: <name> (<id>)`, with its raw bytes in the Hex view and the error in the inspector and the Log tab.
- A packet that decodes but leaves unread bytes is flagged `(+N unread)`.
- Disconnect packets show as `DISCONNECT` with their reason and message, and transport-level closes are logged in red as `CONNECTION CLOSED` with the reason.
- The export button (toolbar) writes `captures/gateway-<timestamp>.json` with, per packet, time, offset, direction, client, id, name, size, decode issue, decoded debug text and full hex, plus the event log.

### Filtering

The search box takes a small query language:

| Query | Shows |
| --- | --- |
| `text move` | packets whose name contains any of the words |
| `-move` / `!move` | hides packets whose name contains the word |
| `id:9` | packets with that id |
| `dir:c2s` / `dir:s2c` | one direction |
| `from:192.168` | clients whose address contains the text |
| `size:>1000` | packets by size in bytes (`<`, `>`, `=`) |

The **Filters** button lists every packet type and client seen so far, each with Show / Only / Hide.
Right-click a packet for the same actions on its type or client.
