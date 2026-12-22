#!/usr/bin/env bash
# Builds the release files into dist/: packaging/release.sh [x86_64] [arm64]
# Needs Rust with the musl targets, cargo-zigbuild, Zig and Node.
set -euo pipefail
cd "$(dirname "$0")/.."
(cd web && npm ci --silent && npm run -s check && npm run -s build)
mkdir -p dist
(($#)) || set -- x86_64 arm64
for arch in "$@"; do
  target=${arch/arm64/aarch64}-unknown-linux-musl
  cargo zigbuild --release --target "$target"
  rm -rf "dist/$arch" && mkdir "dist/$arch"
  cp -R "target/$target/release/hosty" packaging install.sh "dist/$arch/"
  chmod 755 "dist/$arch/hosty" "dist/$arch/install.sh"
  tar -czf "dist/hosty-linux-$arch.tar.gz" -C "dist/$arch" hosty packaging install.sh
done
sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1 >dist/VERSION
(cd dist && sha256sum hosty-linux-*.tar.gz | tr -d '*' >SHA256SUMS)
