# Packaging

`Dockerfile` builds a static musl binary from source in a cached BuildKit stage and runs it as a non-root user on Alpine. The image exposes port 8888, listens on all interfaces, and checks `/health`; only CA certificates are installed beyond the base system.

`.dockerignore` removes build outputs, Git metadata, Python sources, caches, and other files that are not required to compile the Rust crate from the Docker build context.

`docker/Dockerfile.prebuilt` packages binaries already compiled by the release workflow for AMD64 and ARM64. It has the same non-root Alpine runtime as the source build and lets the workflow publish a multi-architecture image without recompiling.

`nfpm.yaml` defines the `hexstrike-ai-rs` Debian and RPM packages. Each package installs `/usr/bin/hexstrike`, the systemd unit, the README, and the MIT license; the workflow supplies the version, architecture, and staged musl binary.

`packaging/hexstrike.service` runs the server under systemd with a dynamic user, automatic restart after failure, a private writable temporary directory, and filesystem and kernel hardening. External security tools remain external dependencies and can still be executed from `PATH`.

`install.sh` detects macOS or Linux and the CPU architecture, selects a release or accepts `--version`, verifies the archive against `SHA256SUMS`, and installs the binary into `/usr/local/bin` or the directory given with `--dir`. Run it as `sh install.sh --help` for usage; `HEXSTRIKE_VERSION` can also select a version.

`packaging/homebrew/hexstrike.rb` is the template for the `liusc45/homebrew-tap` formula. The release workflow replaces its version and macOS checksum placeholders, and the resulting `hexstrike.rb` is published with the release.

`.github/workflows/ci.yml` checks formatting, Clippy, tests, dependencies, workflow syntax, and container health and shutdown on pushes to `master` and feature branches and on pull requests.

`.github/workflows/release.yml` builds the four release targets, creates tarballs, checksums, Debian and RPM packages, and the rendered Homebrew formula, and publishes the container image.

## Releases

Create and push a tag named `vX.Y.Z`; no additional secrets are needed beyond the automatic `GITHUB_TOKEN`. The workflow creates a GitHub release containing the four tarballs, `SHA256SUMS`, two `.deb` files, two `.rpm` files, and `hexstrike.rb`, with generated notes. It also pushes AMD64/ARM64 images to `ghcr.io/liusc45/hexstrike-ai-rs` with semantic-version tags and `latest`.

## Installation

For Homebrew, copy the released `hexstrike.rb` into the Formula directory of the `liusc45/homebrew-tap` repository, commit it, and run `brew install liusc45/tap/hexstrike`. For a direct install, run `sh install.sh` from a checkout or download the script and run it; use `--version X.Y.Z` and `--dir PATH` to override its defaults.

On Debian-based systems, download the matching package and run `sudo apt install ./hexstrike-ai-rs_X.Y.Z_amd64.deb`, replacing `amd64` with `arm64` when appropriate. On RPM-based systems, run `sudo dnf install ./hexstrike-ai-rs_X.Y.Z_amd64.rpm` or the ARM64 package, then enable the service with `sudo systemctl enable --now hexstrike`.

Run the container with `docker run --rm -p 127.0.0.1:8888:8888 ghcr.io/liusc45/hexstrike-ai-rs:6.1.0`. Security tools are intentionally not bundled; add the ones you need in a derived image:

```dockerfile
FROM ghcr.io/liusc45/hexstrike-ai-rs:6.1.0
USER root
RUN apk add --no-cache nmap
USER hexstrike
```
