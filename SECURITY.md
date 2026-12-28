# Security Policy

## Supported versions

Security fixes go into the latest `v<x.y.z>` release of this fork. Windows and Linux builds are
maintained upstream: report issues in them at
[aliumutidiz/frame-rust](https://github.com/aliumutidiz/frame-rust/security/advisories/new).

## Reporting a vulnerability

If you find a security issue in the macOS app (for example path traversal in package or archive
extraction, symlinks that escape a wallpaper folder, unsafe IPC, the Steam sign-in or the
DepotDownloader download), please **do not open a public issue**.

Report it privately through
[GitHub Security Advisories](https://github.com/ExorTek/frame-rust-for-mac/security/advisories/new).
Include steps to reproduce and the affected version.

## Release integrity

- The DMG is built and uploaded by GitHub Actions (`release-macos.yml`) from a `v<x.y.z>` tag (ADR 0010).
- Every release has `SHA256SUMS-macos.txt`: `shasum -a 256 --ignore-missing -c SHA256SUMS-macos.txt`.
- Every DMG has a build provenance attestation:
  `gh attestation verify <dmg> --repo ExorTek/frame-rust-for-mac`.
- The bundled `libmpv.2.dylib` is built by `scripts/build-libmpv-macos.sh` from pinned source
  commits.
- DepotDownloader is not bundled; the app downloads it on first use and checks pinned SHA-256
  hashes of the zip and of the binary before every start.
- The app is ad-hoc signed and not notarized.
