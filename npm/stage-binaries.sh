#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: stage-binaries.sh <version> <dist-dir>" >&2
  exit 2
}

version="${1:-}"
dist="${2:-}"
[[ -n "$version" && -n "$dist" ]] || usage

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

stage() {
  local target="$1" dir="$2" exe="letcode"
  local unpacked="${dist}/unpacked/${target}"

  rm -rf "$unpacked"
  mkdir -p "$unpacked"
  case "$target" in
    *windows*)
      exe="letcode.exe"
      unzip -q -o "${dist}/letcode-${version}-${target}.zip" -d "$unpacked"
      ;;
    *)
      tar -xzf "${dist}/letcode-${version}-${target}.tar.gz" -C "$unpacked"
      ;;
  esac

  mkdir -p "${root}/npm/${dir}/bin"
  cp "${unpacked}/letcode-${version}-${target}/${exe}" "${root}/npm/${dir}/bin/${exe}"
  chmod +x "${root}/npm/${dir}/bin/${exe}"
  cp "${root}/LICENSE" "${root}/npm/${dir}/LICENSE"
}

stage x86_64-unknown-linux-gnu letcode-linux-x64
stage aarch64-unknown-linux-gnu letcode-linux-arm64
stage x86_64-apple-darwin letcode-darwin-x64
stage aarch64-apple-darwin letcode-darwin-arm64
stage x86_64-pc-windows-msvc letcode-win32-x64
stage aarch64-pc-windows-msvc letcode-win32-arm64
cp "${root}/LICENSE" "${root}/npm/letcode/LICENSE"

ls -lh "${root}"/npm/*/bin
