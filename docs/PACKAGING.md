# Packaging

Run it from source, or from an image you build locally. There is no GitHub release yet, so `install.sh`, Homebrew, and `ghcr.io/liusc45/hexstrike-ai-rs` do not install anything.

## Now

```bash
cargo build --release
./target/release/hexstrike serve
```

If port 8888 is taken, pass `--port 8899`.

```bash
docker build -t hexstrike-ai-rs .
docker run --rm -e HEXSTRIKE_TOKEN=change-me -p 127.0.0.1:8888:8888 hexstrike-ai-rs
```

The image is Alpine, the process is not root, and `/health` is the healthcheck. It does not include nmap or the other tools. The container command listens on `0.0.0.0` inside the image. Keep the published port on `127.0.0.1`. A non-loopback bind of the binary itself requires `--token` or `HEXSTRIKE_TOKEN`.

The MCP client stays `hexstrike_mcp.py`. Run `uv sync`, then `uv run python hexstrike_mcp.py --server http://127.0.0.1:8888 --lazy`. That installs `mcp` and `requests` only. The old server's packages are `uv sync --group server`, not the default.

## What a release will publish

A `vX.Y.Z` tag runs `.github/workflows/release.yml`. It publishes tarballs for macOS arm64 and x86_64 and for Linux musl amd64 and arm64, `SHA256SUMS`, one `.deb` and one `.rpm` per architecture, the `hexstrike.rb` formula, and the image `ghcr.io/liusc45/hexstrike-ai-rs`. No secret is required beyond `GITHUB_TOKEN`.

| File | Role |
|---|---|
| `Dockerfile` | Image built from source. |
| `docker/Dockerfile.prebuilt` | Image used by the workflow, with the binary already compiled. |
| `install.sh` | Downloads the release tarball, checks the SHA-256, and installs it. |
| `nfpm.yaml` | `.deb` and `.rpm` recipe. The binary is `hexstrike`. The package name is `hexstrike-ai-rs`. |
| `packaging/hexstrike.service` | systemd unit. `DynamicUser`, restart on failure. |
| `packaging/homebrew/hexstrike.rb` | Template. The workflow fills in the version and checksums. Copy the result into the `liusc45/homebrew-tap` tap. |
| `.github/workflows/ci.yml` | fmt, clippy, tests, cargo-deny, and a container start. |

`install.sh --help` documents `--version` and `--dir`. Until the tag exists, that path fails because there is no archive to download.
