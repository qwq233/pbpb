# pbpb

An asynchronous Rust pastebin and URL shortener based on the [ptpb/pb protocol](https://github.com/ptpb/pb/tree/a885f8a7d651a50a6ce7c82565cf2fd135797c00). A single executable serves the HTTP API and the Mantine web interface. See /a for the built-in guide.

## Build

Use current stable Rust, Node.js 26, pnpm 10 and a native C toolchain. Cargo builds the web/ application with pnpm, then embeds its assets. No Node.js runtime, CDN or database server is needed after compilation.

```
cargo build --release --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --check
```

Run the pbpb binary in a writable working directory. Use one process per data directory. The default address is http://127.0.0.1:10002.

For live UI development, keep the Rust service running at its default address and run `pnpm --dir web dev`. Production assets use the current origin. The interface starts in dark mode. The appearance menu stores the choice of dark, light or system theme locally.

## Use

```
echo hello | curl -F c=@- http://127.0.0.1:10002/
curl -F file=@log.txt -F p=1 -F s=3600 http://127.0.0.1:10002/
curl -d content=hello http://127.0.0.1:10002/?u=1
curl -H "Content-Type: application/octet-stream" --data-binary @blob.bin http://127.0.0.1:10002/
curl -H "Accept: application/json" -F c=@notes.md http://127.0.0.1:10002/~notes
curl -X REPORT http://127.0.0.1:10002/~notes
curl -X PUT -F c=@revision.md http://127.0.0.1:10002/UUID
curl -X DELETE http://127.0.0.1:10002/UUID
curl -F c=https://example.org http://127.0.0.1:10002/u
```

POST returns YAML by default, or JSON for an explicit Accept header. Save the UUID from the first response. The URL is a read link. Treat the UUID as a secret and redact it from proxy logs. Private pastes omit the short ID. A long ID is content-derived and anyone with the digest can read the paste. Do not use pbpb to store secrets.

Custom labels remain readable even on private pastes. Reposting identical bytes in a namespace returns the existing paste without its UUID. A different filename selects a different URL extension for that response only. An explicit label that differs from the original, a change in visibility or redirect type, or a PUT that would overwrite another paste returns 409.

GET and HEAD accept a short ID, long ID, SHA-1 digest or custom label, optionally followed by a file extension. REPORT returns metadata. Use /ID/py for source highlighting, /r/ID.md for Markdown, /r/ID.rst for reStructuredText and /t/ID for asciicast playback. POST to /r and /t for previews.

The browser runs highlight.js and handles line links, themes and playback. Use /ID/py?style=github-dark#L-3 for a specific theme and line. Query /l, /lf and /ls for the generated catalogs. Text format returns raw source. Terminal aliases show the highlighted viewer in browsers and return plain text without ANSI colors to curl. Language and markup extension coverage differs from Pygments and Docutils.

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| LISTEN_ADDRESS | 127.0.0.1 | Bind address |
| LISTEN_PORT | 10002 | HTTP port |
| PUBLIC_URL | request origin | External HTTP(S) origin for links |
| MAX_PASTE_MIB | 32 | Maximum decoded paste size in MiB |
| DEFAULT_NAMESPACE | PUBLIC_URL host | Main domain when namespaces are enabled |
| NAMESPACES | empty | Comma-separated allowed namespace domains |
| RUST_LOG | pbpb=info | Log filter |

Configure PUBLIC_URL and validate incoming Host headers at the reverse proxy. Terminate TLS and apply appropriate rate limits at the proxy. Allow REPORT and the upload methods. Size proxy request limits to account for form or JSON encoding.

Namespace registration is disabled by default. Restrict POST /n/ at the proxy to authorized administrators before enabling domains. POST /n/example.org issues a domain UUID once. Supply that UUID as X-Namespace-Auth on the namespace host for POST, PUT and DELETE /label. GET /n/example.org returns public registration metadata. Use labels that do not conflict with built-in routes such as /s or /a.

## Retention

Use sunset or s with positive seconds or an RFC 3339 timestamp. The maximum and default are 30 days from creation. A longer lifetime returns 400. Updates and duplicates never extend it. All links expire immediately at the deadline. A startup pass and a minute timer delete expired records and files, retrying pending file deletions.

SQLite, its WAL and the blob store live together in data/. Pastes over 8 MiB are stored in data/blobs/. Stop the service before copying the entire directory for a consistent backup. Backups need their own retention policy.

## Deployment

After the first public release, download the standalone Compose file into an empty directory. Docker Compose 2.24 or newer supports the optional environment file.

```
wget https://raw.githubusercontent.com/qwq233/pbpb/master/docker-compose.yml
docker compose up -d
```

To customize the service, save [`.env.example`](.env.example) as `.env` next to `docker-compose.yml`, edit it, then run `docker compose up -d` again. Compose loads it automatically. Keep `LISTEN_ADDRESS=0.0.0.0` inside Docker and use `PBPB_BIND` and `PBPB_PORT` for the published address.

Compose pulls `ghcr.io/qwq233/pbpb:latest` and persists `/app/data` in a named volume. No checkout or build is required. Each push to `master` publishes a linux/amd64 image tagged `latest` and `sha-<full commit SHA>` to GHCR. To pin a release, replace `latest` in the Compose file with its commit tag. Local runs with `act` load the image without logging in or publishing. Make the package public to allow anonymous pulls. Private packages require a registry login.

For systemd, run these commands from the source checkout after the release build.

```
sudo install -m 0755 target/release/pbpb /usr/local/bin/pbpb
sudo install -m 0644 pbpb.service /etc/systemd/system/pbpb.service
sudo systemctl daemon-reload
sudo systemctl enable --now pbpb.service
curl -fsS http://127.0.0.1:10002/s
```

Optional settings go in /etc/default/pbpb. StateDirectory creates /var/lib/pbpb and the service writes to /var/lib/pbpb/data.
