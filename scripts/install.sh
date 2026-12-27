#!/usr/bin/env bash
set -euo pipefail

REPO="${LUST_REPO:-alephnot/lust}"
INSTALL_DIR="${LUST_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${LUST_VERSION:-latest}"

os="$(uname -s)"
arch="$(uname -m)"
case "${os}-${arch}" in
  Linux-x86_64) target="x86_64-unknown-linux-gnu" ;;
  Linux-aarch64|Linux-arm64) target="aarch64-unknown-linux-gnu" ;;
  Darwin-arm64|Darwin-aarch64) target="aarch64-apple-darwin" ;;
  Darwin-x86_64) target="x86_64-apple-darwin" ;;
  *)
    echo "Unsupported platform: ${os}-${arch}. Build from source with: cargo install --git https://github.com/${REPO}" >&2
    exit 1
    ;;
esac

if [[ "$VERSION" == "latest" ]]; then
  tag="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1)"
else
  tag="$VERSION"
fi
if [[ -z "$tag" ]]; then
  echo "Could not resolve release tag for ${REPO}." >&2
  exit 1
fi

pkg="lust-${tag}-${target}"
url="https://github.com/${REPO}/releases/download/${tag}/${pkg}.tar.gz"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Downloading ${url}..."
curl -fsSL "$url" -o "${tmp}/${pkg}.tar.gz"
curl -fsSL "${url}.sha256" -o "${tmp}/${pkg}.tar.gz.sha256"
(
  cd "$tmp"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c "${pkg}.tar.gz.sha256"
  else
    shasum -a 256 -c "${pkg}.tar.gz.sha256"
  fi
)
tar -C "$tmp" -xzf "${tmp}/${pkg}.tar.gz"
mkdir -p "$INSTALL_DIR"
install -m 0755 "${tmp}/${pkg}/lust" "${INSTALL_DIR}/lust"
echo "Installed lust ${tag} to ${INSTALL_DIR}/lust"
