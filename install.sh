#!/bin/sh
# Install either the standalone Rust CLI or the macOS/Linux GUI (including CLI).
set -eu
version=${IMG_VERSION:-latest}
product=${IMG_PRODUCT:-cli}
download_base=${IMG_DOWNLOAD_BASE:-https://becomeopc.com/dl/img/latest}
download_base=${download_base%/}
release_api=${IMG_RELEASE_API:-https://becomeopc.com/api/v1/releases/public/products/img/latest}
force_install=0
case "${IMG_INSTALL_FORCE:-0}" in
  1|true|TRUE|yes|YES) force_install=1 ;;
  0|''|false|FALSE|no|NO) force_install=0 ;;
  *) echo "img installer: invalid IMG_INSTALL_FORCE value: ${IMG_INSTALL_FORCE}" >&2; exit 2 ;;
esac
while [ "$#" -gt 0 ]; do
  case "$1" in
    --cli|cli) product=cli ;;
    --gui|gui) product=gui ;;
    --force|-f) force_install=1 ;;
    --help|-h)
      cat <<'EOF'
Usage: install.sh [--cli|--gui] [--force]
Environment:
  IMG_PRODUCT            cli (default) or gui
  IMG_INSTALL_DIR        CLI install directory (default: ~/.local/bin)
  IMG_APP_DIR            macOS GUI install directory (default: ~/Applications)
  IMG_INSTALL_FORCE      Set to 1 to install even if another channel is detected
  IMG_EXPECTED_SHA256    Optional expected SHA-256 hex digest to pin the archive
  IMG_DOWNLOAD_BASE      Download base URL (default: https://becomeopc.com/dl/img/latest)
  IMG_RELEASE_API        Release metadata URL (default: https://becomeopc.com/api/v1/releases/public/products/img/latest)
  IMG_VERSION            Version (local GUI packages only; remote serves latest)
  IMG_LOCAL_PACKAGE_DIR  Install from a local package directory instead of downloading
EOF
      exit 0
      ;;
    '') ;;
    *) echo 'Usage: install.sh [--cli|--gui] [--force]' >&2; exit 2 ;;
  esac
  shift
done
fail() { echo "img installer: $*" >&2; exit 1; }
warn() { echo "img installer: $*" >&2; }
case "$product" in cli|gui) ;; *) fail 'choose cli or gui';; esac
case "$(uname -s)" in Darwin) os=darwin;; Linux) os=linux;; *) fail 'use install.ps1 on Windows';; esac
case "$(uname -m)" in x86_64|amd64) arch=amd64; gui_arch=x86_64;; arm64|aarch64) arch=arm64; gui_arch=arm64;; *) fail 'unsupported architecture';; esac
if [ "$product" = gui ] && [ "$os" = linux ] && [ "$arch" != amd64 ]; then fail 'Linux GUI packages currently require x86_64; ARM64 can use --cli'; fi
if [ -z "${IMG_LOCAL_PACKAGE_DIR:-}" ]; then command -v curl >/dev/null 2>&1 || fail 'curl is required'; fi

normalize_dir() {
  _d=$1
  while [ "$_d" != "/" ] && [ "${_d%/}" != "$_d" ]; do
    _d=${_d%/}
  done
  if [ -d "$_d" ]; then
    (CDPATH= cd -- "$_d" && pwd)
  else
    _parent=$(dirname -- "$_d")
    _base=$(basename -- "$_d")
    if [ -d "$_parent" ]; then
      _parent=$(CDPATH= cd -- "$_parent" && pwd)
      if [ "$_parent" = "/" ]; then printf '/%s\n' "$_base"
      else printf '%s/%s\n' "$_parent" "$_base"; fi
    else
      printf '%s\n' "$_d"
    fi
  fi
}

binary_version() {
  _bin=$1
  if [ -L "$_bin" ] && [ ! -e "$_bin" ]; then
    printf 'broken symlink\n'
    return
  fi
  _out=''
  if [ -x "$_bin" ]; then
    _out=$("$_bin" --version 2>/dev/null | head -n 1 | tr -d '\r' || true)
    if [ -z "$_out" ]; then
      _out=$("$_bin" version 2>/dev/null | head -n 1 | tr -d '\r' || true)
    fi
  fi
  if [ -n "$_out" ]; then printf '%s\n' "$_out"; else printf 'unknown version\n'; fi
}

seen_paths='
'
has_seen_path() {
  case "$seen_paths" in
    *"
$1
"*) return 0 ;;
    *) return 1 ;;
  esac
}
mark_seen_path() {
  seen_paths="${seen_paths}$1
"
}

conflicts=''
conflict_hints=''
add_conflict() {
  _channel=$1
  _path=$2
  _ver=$3
  _hint=$4
  if [ -n "$conflicts" ]; then
    conflicts="$conflicts
  - $_channel: $_path ($_ver)"
  else
    conflicts="  - $_channel: $_path ($_ver)"
  fi
  if [ -n "$_hint" ]; then
    case "$conflict_hints" in
      *"$_hint"*) ;;
      *)
        if [ -n "$conflict_hints" ]; then
          conflict_hints="$conflict_hints; $_hint"
        else
          conflict_hints="$_hint"
        fi
        ;;
    esac
  fi
}

install_dir=${IMG_INSTALL_DIR:-"$HOME/.local/bin"}
install_dir_norm=$(normalize_dir "$install_dir")
[ ! -d "$install_dir_norm/img" ] || fail 'CLI destination is a directory'
target_img="$install_dir_norm/img"
target_display=$target_img
if [ "$product" = gui ] && [ "$os" = linux ]; then
  target_display='system package via apt-get'
fi

# Detect existing installations across channels to avoid silent PATH shadowing.
brew_prefixes=${IMG_BREW_PREFIXES-/opt/homebrew:/usr/local}
brew_cmd=${IMG_BREW_CMD:-}
if [ -z "$brew_cmd" ]; then
  brew_cmd=$(command -v brew 2>/dev/null || true)
fi
if [ -n "$brew_cmd" ] && [ -x "$brew_cmd" ]; then
  _brew_inferred=$(normalize_dir "$(dirname -- "$(dirname -- "$brew_cmd")")")
  case ":$brew_prefixes:" in
    *":$_brew_inferred:"*) ;;
    *) brew_prefixes="${brew_prefixes:+$brew_prefixes:}$_brew_inferred" ;;
  esac
fi
_rest=$brew_prefixes
while [ -n "$_rest" ]; do
  case "$_rest" in
    *:*) _prefix=${_rest%%:*}; _rest=${_rest#*:} ;;
    *) _prefix=$_rest; _rest='' ;;
  esac
  [ -n "$_prefix" ] || continue
  _prefix_norm=$(normalize_dir "$_prefix")
  _brew_img="$_prefix_norm/bin/img"
  if [ -e "$_brew_img" ] || [ -L "$_brew_img" ]; then
    _prefix_brew="$_prefix_norm/bin/brew"
    if [ ! -x "$_prefix_brew" ]; then _prefix_brew=$brew_cmd; fi
    if [ -n "$_prefix_brew" ] && [ -x "$_prefix_brew" ]; then
      if "$_prefix_brew" list --formula 2>/dev/null | grep -Eq '^(becomeopc/tap/)?img$'; then
        if ! has_seen_path "$_brew_img"; then
          mark_seen_path "$_brew_img"
          add_conflict "Homebrew formula" "$_brew_img" "$(binary_version "$_brew_img")" "brew upgrade img (or brew uninstall img)"
        fi
      fi
    fi
  fi
done

npm_cmd=${IMG_NPM_CMD:-}
if [ -z "$npm_cmd" ]; then
  npm_cmd=$(command -v npm 2>/dev/null || true)
fi
if [ -n "$npm_cmd" ] && [ -x "$npm_cmd" ]; then
  _npm_prefix=$("$npm_cmd" prefix -g 2>/dev/null | tr -d '\r' || true)
  if [ -n "$_npm_prefix" ]; then
    _npm_prefix=$(normalize_dir "$_npm_prefix")
    _npm_img="$_npm_prefix/bin/img"
    _npm_pkg="$_npm_prefix/lib/node_modules/@becomeopc/img"
    _npm_pkg_plain="$_npm_prefix/lib/node_modules/img"
    _npm_detected=0
    if [ -L "$_npm_img" ]; then
      _npm_link=$(readlink "$_npm_img" 2>/dev/null || true)
      case "$_npm_link" in
        *node_modules*) _npm_detected=1 ;;
      esac
    fi
    if [ -d "$_npm_pkg" ]; then
      _npm_detected=1
    elif [ -e "$_npm_img" ] && [ -d "$_npm_pkg_plain" ]; then
      _npm_detected=1
    fi
    if [ "$_npm_detected" = 1 ]; then
      if [ -e "$_npm_img" ] || [ -L "$_npm_img" ]; then
        _npm_report=$_npm_img
        _npm_ver=$(binary_version "$_npm_img")
      else
        _npm_report=$_npm_pkg
        _npm_ver=$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$_npm_pkg/package.json" 2>/dev/null | head -n 1 || true)
        [ -n "$_npm_ver" ] || _npm_ver='unknown version'
      fi
      if ! has_seen_path "$_npm_report"; then
        mark_seen_path "$_npm_report"
        add_conflict "npm global" "$_npm_report" "$_npm_ver" "npm update -g @becomeopc/img (or npm uninstall -g @becomeopc/img)"
      fi
    fi
  fi
fi

default_local_img="$(normalize_dir "$HOME/.local/bin")/img"
if [ -e "$default_local_img" ] || [ -L "$default_local_img" ]; then
  if [ "$default_local_img" != "$target_img" ] && ! has_seen_path "$default_local_img"; then
    mark_seen_path "$default_local_img"
    add_conflict "existing ~/.local/bin install" "$default_local_img" "$(binary_version "$default_local_img")" "remove $default_local_img or install to $(dirname -- "$default_local_img")"
  fi
fi

_path_img=$(command -v img 2>/dev/null || true)
if [ -n "$_path_img" ]; then
  _path_norm="$(normalize_dir "$(dirname -- "$_path_img")")/$(basename -- "$_path_img")"
  if [ "$_path_norm" != "$target_img" ] && ! has_seen_path "$_path_norm"; then
    mark_seen_path "$_path_norm"
    add_conflict "other PATH install" "$_path_norm" "$(binary_version "$_path_norm")" "remove $_path_norm or adjust PATH"
  fi
fi

if [ -e "$target_img" ] || [ -L "$target_img" ]; then
  if ! has_seen_path "$target_img"; then
    if [ "$product" = cli ] && [ -L "$target_img" ]; then
      _target_link=$(readlink "$target_img" 2>/dev/null || true)
      case "$_target_link" in
        *.app/Contents/MacOS/img)
          mark_seen_path "$target_img"
          add_conflict "Desktop GUI bundled CLI" "$target_img -> $_target_link" "$(binary_version "$target_img")" "update via Img.app or install.sh --gui"
          ;;
        *)
          warn "existing installation found at $target_img ($(binary_version "$target_img")); upgrading in place."
          ;;
      esac
    else
      warn "existing installation found at $target_img ($(binary_version "$target_img")); upgrading in place."
    fi
  fi
fi

if [ -n "$conflicts" ]; then
  printf 'img installer: detected existing img installation(s) from another channel:\n%s\n' "$conflicts" >&2
  printf 'img installer: installing to %s may cause PATH shadowing between channels.\n' "$target_display" >&2
  if [ -n "$conflict_hints" ]; then
    printf 'img installer: recommended: %s.\n' "$conflict_hints" >&2
  fi
  if [ "$force_install" = 1 ]; then
    warn 'continuing because IMG_INSTALL_FORCE=1 / --force is set.'
  elif [ "${IMG_NONINTERACTIVE:-0}" != 1 ] && [ -z "${CI:-}" ] && [ -t 0 ] && [ -t 1 ]; then
    printf 'Proceed anyway and install to %s? [y/N] ' "$target_display" >&2
    IFS= read -r _reply || _reply=''
    case "$_reply" in
      y|Y|yes|YES) ;;
      *) fail 'installation aborted to avoid PATH shadowing (re-run with IMG_INSTALL_FORCE=1 or --force to override)' ;;
    esac
  elif [ "${IMG_NONINTERACTIVE:-0}" != 1 ] && [ -z "${CI:-}" ] && [ -t 1 ] && [ -t 2 ] && ( : </dev/tty ) 2>/dev/null; then
    printf 'Proceed anyway and install to %s? [y/N] ' "$target_display" >&2
    IFS= read -r _reply </dev/tty || _reply=''
    case "$_reply" in
      y|Y|yes|YES) ;;
      *) fail 'installation aborted to avoid PATH shadowing (re-run with IMG_INSTALL_FORCE=1 or --force to override)' ;;
    esac
  else
    fail 'refusing to install in non-interactive mode to avoid PATH shadowing. Re-run with IMG_INSTALL_FORCE=1 (or --force) to install anyway.'
  fi
fi

tmp=$(mktemp -d)
cli_stage=''
staged_app=''
backup_app=''
gui_dest=''
cleanup() {
  if [ -n "$backup_app" ] && [ -d "$backup_app" ] && [ ! -e "$gui_dest" ]; then mv "$backup_app" "$gui_dest"; fi
  [ -z "$staged_app" ] || rm -rf "$staged_app"
  [ -z "$cli_stage" ] || rm -rf "$cli_stage"
  [ -z "$tmp" ] || rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

fetch_asset() {
  if [ -n "${IMG_LOCAL_PACKAGE_DIR:-}" ]; then cp "$IMG_LOCAL_PACKAGE_DIR/$1" "$tmp/$1";
  else curl --proto '=https' --proto-redir '=https' -fsSL "$base/$1" -o "$tmp/$1"; fi
}

compute_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print tolower($1)}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print tolower($1)}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$1" | awk '{print tolower($NF)}'
  else
    fail 'sha256sum, shasum, or openssl is required'
  fi
}

if [ "$product" = cli ]; then
  asset="img_${os}_${arch}.tar.gz"
  [ -n "${IMG_LOCAL_PACKAGE_DIR:-}" ] || [ "$version" = latest ] || fail 'version pinning is not supported; the platform serves the latest release'
  checksum=checksums.txt
else
  version=${version#desktop-v}; version=${version#v}
  if [ -n "${IMG_LOCAL_PACKAGE_DIR:-}" ]; then
    printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail 'set IMG_VERSION when installing a local GUI package'
  elif [ "$version" = latest ]; then
    curl --proto '=https' --proto-redir '=https' -fsSL "$release_api" -o "$tmp/latest.json"
    version=$(tr -d '\n' < "$tmp/latest.json" | sed -n 's/.*"release"[[:space:]]*:[[:space:]]*{[^}]*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
  else
    fail 'version pinning is not supported; the platform serves the latest release'
  fi
  printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail 'no published GUI release found on the img platform'
  if [ "$os" = darwin ]; then asset="img-desktop_${version}_macos_${gui_arch}.zip";
  else asset="img-desktop_${version}_linux_x86_64.deb"; fi
  checksum="$asset.sha256"
fi

base=$download_base
fetch_asset "$asset"
fetch_asset "$checksum"

expected=$(tr -d '\r' < "$tmp/$checksum" | awk -v name="$asset" '{ f=$2; sub(/^\*/, "", f); if (f == name) { print tolower($1); exit } }')
printf '%s\n' "$expected" | grep -Eq '^[0-9a-f]{64}$' || {
  rm -f "$tmp/$asset" "$tmp/$checksum"
  fail "package checksum not found for $asset"
}
actual=$(compute_sha256 "$tmp/$asset")
printf '%s\n' "$actual" | grep -Eq '^[0-9a-f]{64}$' || {
  rm -f "$tmp/$asset" "$tmp/$checksum"
  fail "failed to compute SHA-256 for $asset"
}
if [ "$actual" != "$expected" ]; then
  rm -f "$tmp/$asset" "$tmp/$checksum"
  fail "checksum verification failed for $asset (expected $expected, got $actual); temporary files removed"
fi
if [ -n "${IMG_EXPECTED_SHA256:-}" ]; then
  pinned=$(printf '%s' "$IMG_EXPECTED_SHA256" | tr 'A-F' 'a-f' | tr -d '[:space:]')
  printf '%s\n' "$pinned" | grep -Eq '^[0-9a-f]{64}$' || {
    rm -f "$tmp/$asset" "$tmp/$checksum"
    fail 'IMG_EXPECTED_SHA256 must be a 64-character hexadecimal SHA-256 digest'
  }
  if [ "$actual" != "$pinned" ]; then
    rm -f "$tmp/$asset" "$tmp/$checksum"
    fail "checksum verification failed against IMG_EXPECTED_SHA256 for $asset (expected $pinned, got $actual); temporary files removed"
  fi
fi

if [ "$product" = gui ] && [ "$os" = linux ]; then
  command -v apt-get >/dev/null 2>&1 || fail 'GUI installation requires Ubuntu 24.04 / Debian 13 or newer with apt-get'
  if [ "$(id -u)" = 0 ]; then apt-get install --yes "$tmp/$asset";
  else sudo apt-get install --yes "$tmp/$asset"; fi
  echo 'Installed GUI and bundled CLI. Start img from the application menu.'
  exit 0
fi

mkdir -p "$install_dir"
install_dir=$(CDPATH= cd -- "$install_dir" && pwd)
[ ! -d "$install_dir/img" ] || fail 'CLI destination is a directory'

cli_stage=$(mktemp -d "$install_dir/.img-install.XXXXXX")
if [ "$product" = cli ]; then
  tar -xzf "$tmp/$asset" -C "$tmp" img
  [ -f "$tmp/img" ] && [ ! -L "$tmp/img" ] || fail 'package has no standalone img binary'
  install -m 755 "$tmp/img" "$cli_stage/img"
else
  app_dir=${IMG_APP_DIR:-"$HOME/Applications"}
  mkdir -p "$app_dir"
  app_dir=$(CDPATH= cd -- "$app_dir" && pwd)
  gui_dest="$app_dir/Img.app"
  if [ -e "$gui_dest" ] && lsof -t "$gui_dest/Contents/MacOS/img-desktop" >/dev/null 2>&1; then fail 'quit img before replacing an installed GUI'; fi
  ditto -x -k "$tmp/$asset" "$tmp/unpacked"
  app="$tmp/unpacked/Img.app"
  [ -x "$app/Contents/MacOS/img" ] && [ -x "$app/Contents/MacOS/img-desktop" ] || fail 'GUI package is missing the bundled CLI'
  codesign --verify --deep --strict "$app" || fail 'invalid application signature'
  staged_app=$(mktemp -d "$app_dir/.img-app.XXXXXX")
  ditto "$app" "$staged_app/Img.app"
  if [ -e "$gui_dest" ]; then
    backup_app="$staged_app/Previous.app"
    mv "$gui_dest" "$backup_app"
  fi
  mv "$staged_app/Img.app" "$gui_dest"
  ln -s "$gui_dest/Contents/MacOS/img" "$cli_stage/img"
  echo "Installed GUI: $gui_dest"
fi
mv -f "$cli_stage/img" "$install_dir/img"
echo "Installed CLI: $install_dir/img"
"$install_dir/img" version
case ":$PATH:" in
  *":$install_dir:"*)
    _resolved_img=$(command -v img 2>/dev/null || true)
    if [ -n "$_resolved_img" ]; then
      _resolved_norm="$(normalize_dir "$(dirname -- "$_resolved_img")")/$(basename -- "$_resolved_img")"
      if [ "$_resolved_norm" != "$install_dir/img" ]; then
        warn "note: 'img' on PATH currently resolves to $_resolved_norm rather than $install_dir/img"
      fi
    fi
    ;;
  *)
    printf 'Add this directory to PATH: %s\n' "$install_dir"
    ;;
esac
