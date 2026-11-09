#!/usr/bin/env bash
# cleanup.sh: find and clean caches, build folders, Docker/OrbStack leftovers, trash and backups.
#
#   cleanup.sh scan  [--days N] [--min-mb N] [--root DIR]... [--quick] [--out FILE]
#   cleanup.sh clean --tier T[,T...] [--only ID[,ID...]] [--scan FILE] [--yes]
#   cleanup.sh tiers
#
# scan writes one TSV line per item (tier, id, KB, action, what, how) and prints a short report.
# clean reads that scan file, checks each item again and removes only the tiers you name.
# Without --yes, clean is a dry run. The review and info tiers are never removed by this script.
# Works on macOS and Linux with bash 3.2 or newer. It never runs sudo.
set -uo pipefail

TIER_ORDER="cache appcache tmp trash docker deep dev tools review info"
CLEANABLE="cache appcache tmp trash docker deep dev tools"
TMP_DAYS=7
DAYS=14
MIN_KB=$((20 * 1024))
QUICK=0
ROOTS=""
OUT=""
STATE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/ps-cleanup"
LIBC="$HOME/Library/Caches"
XDGC="${XDG_CACHE_HOME:-$HOME/.cache}"
APPSUP="$HOME/Library/Application Support"
HANDLED=""
NOW=$(date +%s)
# Tests may move the clock forward to age fresh files (ctime cannot be set back).
[ "${CLEANUP_TEST:-}" = 1 ] && [ -n "${CLEANUP_TMP_ROOTS:-}" ] && [ -n "${CLEANUP_NOW:-}" ] && NOW=$CLEANUP_NOW

die() { echo "cleanup: $*" >&2; exit 2; }
has() { command -v "$1" >/dev/null 2>&1; }
# t SECS CMD...: run with a time limit (perl is on macOS and almost every Linux).
t() { local s=$1; shift; perl -e 'alarm shift; exec @ARGV' "$s" "$@"; }
mtime() { stat -c %Y "$1" 2>/dev/null || stat -f %m "$1" 2>/dev/null; }
kb_of() { du -xsk "$1" 2>/dev/null | awk '{print $1+0}'; }
human() { awk -v k="${1:-0}" 'BEGIN{ if (k>=1048576) printf "%.1fG", k/1048576; else if (k>=1024) printf "%.0fM", k/1024; else printf "%dK", k }'; }
mark() { HANDLED="$HANDLED$1"$'\n'; }
# No pipe here: grep -q would exit early and pipefail would turn a match into a miss.
handled() { case $'\n'"$HANDLED" in *$'\n'"$1"$'\n'*) return 0 ;; esac; return 1; }
# shellcheck disable=SC2088 # the ~ is text for the report
rel() { case "$1" in "$HOME"/*) printf '~/%s' "${1#"$HOME"/}" ;; *) printf '%s' "$1" ;; esac; }
q() { printf '%q' "$1"; }

emit() { # tier id kb action what how
  local tab=$'\t' nl=$'\n' f
  for f in "$@"; do
    case "$f" in *"$tab"* | *"$nl"*) return 0 ;; esac # a tab or newline in a name would break the TSV
  done
  printf '%s\n' "$1$tab$2$tab$3$tab$4$tab$5$tab${6:-}" >>"$TMP"
}

# add TIER ID PATH ACTION WHAT [HOW]: emit PATH when it exists, is no link and is big enough.
add() {
  local tier=$1 id=$2 p=${3%/} act=$4 what=$5 how=${6:-}
  [ -e "$p" ] || return 0
  [ -L "$p" ] && return 0
  mark "$p"
  local kb; kb=$(kb_of "$p")
  [ "${kb:-0}" -ge "$MIN_KB" ] || return 0
  emit "$tier" "$id" "$kb" "$act" "$what" "$how"
}

# ---------- cache: tool caches that come back on their own ----------
scan_cache() {
  local p d n
  if has brew; then
    p=$(t 30 brew --cache 2>/dev/null)
    [ -n "$p" ] && add cache cache:brew "$p" "cmd:brew cleanup --prune=all -s" "Homebrew downloads (cleanup also drops old versions)"
  fi
  if has pnpm; then
    p=$(t 30 pnpm store path 2>/dev/null)
    [ -n "$p" ] && add cache cache:pnpm-store "$p" "cmd:pnpm store prune" "pnpm store (prune frees only packages no project uses)"
  fi
  add cache cache:pnpm-meta "$LIBC/pnpm" "rmc:$LIBC/pnpm" "pnpm metadata cache"
  add cache cache:pnpm-meta-xdg "$XDGC/pnpm" "rmc:$XDGC/pnpm" "pnpm metadata cache"
  if has uv; then
    p=$(t 30 uv cache dir 2>/dev/null)
    [ -n "$p" ] && add cache cache:uv "$p" "cmd:uv cache clean" "uv (Python) package cache"
  fi
  if has npm; then
    add cache cache:npm "$HOME/.npm/_cacache" "cmd:npm cache clean --force" "npm package cache"
  else
    add cache cache:npm "$HOME/.npm/_cacache" "rmc:$HOME/.npm/_cacache" "npm package cache"
  fi
  add cache cache:npx "$HOME/.npm/_npx" "rmc:$HOME/.npm/_npx" "npx download cache"
  add cache cache:yarn-berry "$HOME/.yarn/berry/cache" "rmc:$HOME/.yarn/berry/cache" "Yarn cache"
  add cache cache:bun "$HOME/.bun/install/cache" "rmc:$HOME/.bun/install/cache" "Bun package cache"
  for p in "$LIBC/pip" "$XDGC/pip"; do add cache "cache:pip:$(rel "$p")" "$p" "rmc:$p" "pip cache"; done
  local ch="${CARGO_HOME:-$HOME/.cargo}"
  add cache cache:cargo-registry-cache "$ch/registry/cache" "rmc:$ch/registry/cache" "Cargo downloaded crates"
  add cache cache:cargo-registry-src "$ch/registry/src" "rmc:$ch/registry/src" "Cargo unpacked crates"
  add cache cache:cargo-git "$ch/git/checkouts" "rmc:$ch/git/checkouts" "Cargo git checkouts"
  if has go; then
    p=$(t 30 go env GOCACHE 2>/dev/null)
    [ -n "$p" ] && add cache cache:go-build "$p" "cmd:go clean -cache" "Go build cache"
    p=$(t 30 go env GOMODCACHE 2>/dev/null)
    [ -n "$p" ] && add cache cache:go-mod "$p" "cmd:go clean -modcache" "Go module cache"
  fi
  add cache cache:gradle "$HOME/.gradle/caches" "rmc:$HOME/.gradle/caches" "Gradle cache"
  add cache cache:maven "$HOME/.m2/repository" "rmc:$HOME/.m2/repository" "Maven repository cache"
  for p in "$LIBC/mise" "$XDGC/mise"; do
    if has mise; then add cache "cache:mise:$(rel "$p")" "$p" "cmd:mise cache clear" "mise download cache"
    else add cache "cache:mise:$(rel "$p")" "$p" "rmc:$p" "mise download cache"; fi
  done
  for p in "$LIBC/ms-playwright" "$XDGC/ms-playwright"; do
    [ -d "$p" ] || continue
    mark "$p"
    for d in "$p"/*/; do
      [ -d "$d" ] || continue
      n=$(basename "$d")
      local fam=${n%-*} rev=${n##*-} max=0 o ofam orev
      case "$rev" in '' | *[!0-9]*) continue ;; esac
      for o in "$p"/*/; do
        o=$(basename "$o"); ofam=${o%-*}; orev=${o##*-}
        case "$orev" in '' | *[!0-9]*) continue ;; esac
        [ "$ofam" = "$fam" ] && [ "$orev" -gt "$max" ] && max=$orev
      done
      [ "$rev" -lt "$max" ] && add cache "cache:playwright:$n" "$d" "rm:${d%/}" "Old Playwright browser $n (newer $fam-$max stays)"
    done
  done
  local xd="$HOME/Library/Developer/Xcode"
  add cache cache:xcode-derived "$xd/DerivedData" "rmc:$xd/DerivedData" "Xcode build data"
  add cache cache:xcode-devicesupport "$xd/iOS DeviceSupport" "rmc:$xd/iOS DeviceSupport" "Xcode device symbols (come back when a device connects)"
  add cache cache:simulator-caches "$HOME/Library/Developer/CoreSimulator/Caches" "rmc:$HOME/Library/Developer/CoreSimulator/Caches" "Simulator caches"
  add cache cache:user-logs "$HOME/Library/Logs" "rmc:$HOME/Library/Logs" "App logs"
  # Every other folder in ~/Library/Caches (macOS) and ~/.cache (Linux and tools), except Apple's own and models.
  for d in "$LIBC"/*/; do
    [ -d "$d" ] || continue
    d=${d%/}; n=$(basename "$d")
    case "$n" in com.apple.* | Homebrew | ps-cleanup) continue ;; esac
    handled "$d" && continue
    add cache "cache:lib:$n" "$d" "rmc:$d" "App cache: $n"
  done
  for d in "$XDGC"/*/; do
    [ -d "$d" ] || continue
    d=${d%/}; n=$(basename "$d")
    case "$n" in ps-cleanup | huggingface | whisper | torch | chroma | lm-studio | ollama) continue ;; esac
    handled "$d" && continue
    add cache "cache:xdg:$n" "$d" "rmc:$d" "Cache: $n"
  done
}

# ---------- appcache: browser-engine caches inside app data (quit the app first) ----------
scan_appcache() {
  [ -d "$APPSUP" ] || return 0
  local d app
  while IFS= read -r -d '' d; do
    app=${d#"$APPSUP"/}; app=${app%%/*}
    add appcache "appcache:${d#"$APPSUP"/}" "$d" "rmc:$d" "App cache: ${d#"$APPSUP"/} (skipped while the app runs)"
  done < <(find "$APPSUP" -maxdepth 4 -type d \( -name Cache -o -name 'Code Cache' -o -name GPUCache \
    -o -name CachedData -o -name DawnGraphiteCache -o -name DawnWebGPUCache -o -name GraphiteDawnCache \
    -o -name ShaderCache -o -name component_crx_cache \) -prune -print0 2>/dev/null)
}

# ---------- trash ----------
# ---------- tmp: your own temp files untouched for TMP_DAYS days ----------
# Roots: /tmp and $TMPDIR, resolved, and only real temp places (a TMPDIR set to home must not count).
# CLEANUP_TMP_ROOTS (one folder per line) replaces them only with CLEANUP_TEST=1, for tests.
TMP_ROOTS=""
root_allowed() { # RESOLVED_DIR
  local r=$1 h; h=$(cd "$HOME" 2>/dev/null && pwd -P)
  case "$r" in '' | / | "$h" | "$HOME") return 1 ;; esac
  case "$h/" in "$r"/*) return 1 ;; esac # a parent of home
  # A test root must say so with a marker file.
  [ "${CLEANUP_TEST:-}" = 1 ] && [ -n "${CLEANUP_TMP_ROOTS:-}" ] && { [ -e "$r/.cleanup-test-root" ]; return; }
  case "$r" in /tmp | /private/tmp | /var/tmp | /private/var/tmp | /private/var/folders/*/*/T) return 0 ;; esac
  return 1
}
set_tmp_roots() {
  local list r out=""
  if [ "${CLEANUP_TEST:-}" = 1 ] && [ -n "${CLEANUP_TMP_ROOTS:-}" ]; then list=$CLEANUP_TMP_ROOTS
  else list="/tmp"$'\n'"${TMPDIR:-/tmp}"; fi
  while IFS= read -r r; do
    r=$(cd "$r" 2>/dev/null && pwd -P) || continue
    root_allowed "$r" || continue
    case $'\n'"$out" in *$'\n'"$r"$'\n'*) continue ;; esac
    out="$out$r"$'\n'
  done <<EOF
$list
EOF
  TMP_ROOTS=$out
}
tmp_roots() { printf '%s' "$TMP_ROOTS"; }
# Paths that running programs of this user hold open, or work in (lsof once per run).
OPEN_LIST=""
set_open_list() {
  has lsof || { OPEN_LIST=""; return 1; }
  OPEN_LIST=$(mktemp "${TMPDIR:-/tmp}/ps-cleanup-ref.XXXXXX") || return 1
  lsof -w -u "$(id -u)" -Fn 2>/dev/null | sed -n 's/^n//p' | sort -u >"$OPEN_LIST"
}
in_use() { # PATH -> 0 when an open file or a working folder sits at or under PATH
  [ -n "$OPEN_LIST" ] && [ -s "$OPEN_LIST" ] || return 0 # no lsof data: treat as in use
  P="$1" awk 'BEGIN { p = ENVIRON["P"] } index($0, p "/") == 1 || $0 == p { f = 1; exit } END { exit !f }' "$OPEN_LIST"
}
# Claude Code sessions that run now: <config>/sessions/<pid>.json whose pid is alive. LIVE holds their
# ids, LIVE_PROJ the temp folder names of their working folders. LIVE_OK=0 when the list cannot be
# trusted (no sessions folder, or a file that does not parse): then no session folder is removed.
LIVE="" LIVE_PROJ="" LIVE_OK=0
json_field() { # FILE KEY -> first value of "KEY": <number or "string">
  tr -d '\n' <"$1" | sed -n 's/.*"'"$2"'"[[:space:]]*:[[:space:]]*"\{0,1\}\([^",}]*\).*/\1/p' | head -1
}
live_sessions() {
  local dir="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/sessions" f pid id cwd good=0 bad=0
  LIVE="" LIVE_PROJ="" LIVE_OK=0
  [ -d "$dir" ] || return 0
  for f in "$dir"/*.json; do
    [ -e "$f" ] || continue
    pid=$(json_field "$f" pid); id=$(json_field "$f" sessionId); cwd=$(json_field "$f" cwd)
    case "$pid" in '' | *[!0-9]*) bad=$((bad + 1)); continue ;; esac
    case "$id" in [0-9a-f]*-*-*-*-*) ;; *) bad=$((bad + 1)); continue ;; esac
    good=$((good + 1))
    kill -0 "$pid" 2>/dev/null || continue
    LIVE="$LIVE$id"$'\n'
    [ -n "$cwd" ] && LIVE_PROJ="$LIVE_PROJ$(printf '%s' "$cwd" | sed 's#[/.]#-#g')"$'\n'
  done
  [ "$good" -gt 0 ] && [ "$bad" -eq 0 ] && LIVE_OK=1
  return 0
}
# newer_than PATH REF -> 0 when PATH holds something changed (mtime or ctime) after REF, a socket,
# a pipe or a device, or crosses into another disk (or REF is missing).
newer_than() {
  [ -n "$2" ] || return 0
  [ -n "$(find "$1" \( -newer "$2" -o -cnewer "$2" -o -type s -o -type p -o -type b -o -type c \) -print 2>/dev/null | head -1)" ] && return 0
  [ -n "$(find "$1" -mindepth 1 -type d -print 2>/dev/null | head -1)" ] || return 1
  [ "$(find "$1" | wc -l)" -eq "$(find "$1" -xdev | wc -l)" ] && return 1
  return 0
}
# tmp_kind PATH -> prints old | claude-session | claude-leftover when PATH may go, else fails.
#   old: an entry of /tmp or $TMPDIR untouched for TMP_DAYS days.
#   claude-session: claude-UID/<project>/<session id> of a session that does not run and sat 1 hour.
#   claude-leftover: another entry of claude-UID (build output and the like) untouched for 6 hours.
# Sockets and service folders always stay: ssh-agent and tmux live there.
tmp_kind() {
  local p=$1 n parent gp root cu
  n=$(basename "$p"); parent=$(dirname "$p"); gp=$(dirname "$parent")
  [ -O "$p" ] && [ ! -L "$p" ] && [ ! -S "$p" ] || return 1
  case "$n" in
    com.apple.* | tmux-* | .X* | .ICE-unix | .font-unix | .Test-unix | ssh-* | gpg-* | systemd-private-* | launchd-* | \
      .s.PGSQL.* | *.sock | *.socket | *.pid | *.lock | ps-cleanup-ref.*) return 1 ;;
  esac
  in_use "$p" && return 1
  while IFS= read -r root; do
    cu="$root/claude-$(id -u)"
    if [ "$parent" = "$root" ]; then
      [ "$n" = "claude-$(id -u)" ] && return 1
      newer_than "$p" "$REF_TMP" && return 1
      echo old; return 0
    fi
    if [ "$parent" = "$cu" ]; then
      case "$n" in -*) return 1 ;; esac # a project folder: its sessions are judged one by one
      newer_than "$p" "$REF_6H" && return 1
      echo claude-leftover; return 0
    fi
    if [ "$gp" = "$cu" ]; then
      case "$(basename "$parent")" in -*) ;; *) return 1 ;; esac
      case "$n" in [0-9a-f]*-*-*-*-*) ;; *) return 1 ;; esac
      [ "$LIVE_OK" = 1 ] || return 1
      case $'\n'"$LIVE" in *$'\n'"$n"$'\n'*) return 1 ;; esac
      case $'\n'"$LIVE_PROJ" in *$'\n'"$(basename "$parent")"$'\n'*) return 1 ;; esac
      newer_than "$p" "$REF_1H" && return 1
      echo claude-session; return 0
    fi
  done < <(tmp_roots)
  return 1
}
tmp_ok() { tmp_kind "$1" >/dev/null; }
scan_tmp() {
  local root d e kb kind proj label
  set_tmp_roots; live_sessions
  if ! set_open_list; then
    emit info info:tmp-no-lsof 0 none "lsof is missing, so temp files were not checked" "install lsof"
    return 0
  fi
  while IFS= read -r root; do
    [ -d "$root" ] || continue
    for d in "$root" "$root/claude-$(id -u)" "$root/claude-$(id -u)"/-*; do
      [ -d "$d" ] && [ ! -L "$d" ] || continue
      while IFS= read -r -d '' e; do
        kb=$(kb_of "$e")
        [ "${kb:-0}" -ge 1024 ] || continue
        kind=$(tmp_kind "$e") || continue
        case "$kind" in
          old) label="Old temp: $e" ;;
          claude-leftover) label="Claude leftover untouched 6 hours: $(basename "$e")" ;;
          claude-session) proj=$(basename "$(dirname "$e")"); label="Claude temp of a closed session: $proj/$(basename "$e")" ;;
        esac
        emit tmp "tmp:$e" "$kb" "rm:$e" "$label" "$kind"
      done < <(find "$d" -mindepth 1 -maxdepth 1 -print0 2>/dev/null)
    done
    # macOS keeps its own caches next to $TMPDIR: listed only.
    case "$root" in
      */T)
        for e in "${root%/T}/C" "${root%/T}/X"; do
          [ -d "$e" ] && emit info "info:system:$e" "$(kb_of "$e")" none "macOS cache $e (macOS manages it)" "leave it; a restart frees some"
        done ;;
    esac
  done < <(tmp_roots)
  [ -d /private/var/vm ] && emit info info:system:swap "$(kb_of /private/var/vm)" none "Swap and sleep image /private/var/vm" "never delete; it shrinks after a restart"
}

scan_trash() {
  add trash trash:home "$HOME/.Trash" "rmc:$HOME/.Trash" "Trash (gone for good after this)"
  add trash trash:xdg "$HOME/.local/share/Trash" "rmc:$HOME/.local/share/Trash" "Trash (gone for good after this)"
}

# ---------- docker / deep: Docker or OrbStack ----------
docker_kb() { # "8.639GB (64%)" -> KB
  printf '%s\n' "$1" | awk '{ v=$1; n=v+0; u=v; gsub(/[0-9.]/,"",u);
    m=1; if (u=="kB"||u=="KB") m=1000; else if (u=="MB") m=1e6; else if (u=="GB") m=1e9; else if (u=="TB") m=1e12;
    printf "%d\n", n*m/1024 }'
}
scan_docker() {
  has docker || return 0
  if ! t 15 docker info >/dev/null 2>&1; then
    if has orb; then emit info info:orbstack-stopped 0 none "OrbStack is not running, so its containers were not checked" "orb start"
    else emit info info:docker-stopped 0 none "Docker is not running, so its containers were not checked" "start Docker"; fi
    return 0
  fi
  local type rec kb
  while IFS='|' read -r type _ rec; do
    kb=$(docker_kb "$rec")
    case "$type" in
      Containers) [ "$kb" -gt 0 ] && emit docker docker:containers "$kb" "cmd:docker container prune -f" "Stopped containers" ;;
      "Build Cache") [ "$kb" -gt 0 ] && emit docker docker:build-cache "$kb" "cmd:docker builder prune -af" "Build cache" ;;
      Images) [ "$kb" -gt 0 ] && emit deep deep:images "$kb" "cmd:docker image prune -af" "Images no container uses (pull again later)" ;;
      "Local Volumes") [ "$kb" -gt 0 ] && emit deep deep:volumes "$kb" "cmd:docker volume prune -af" "Volumes no container uses (their data is lost)" ;;
    esac
  done < <(t 60 docker system df --format '{{.Type}}|{{.Size}}|{{.Reclaimable}}' 2>/dev/null)
  local dang=0 s
  while IFS= read -r s; do dang=$((dang + $(docker_kb "$s"))); done < <(t 30 docker images -f dangling=true --format '{{.Size}}' 2>/dev/null)
  [ "$dang" -gt 0 ] && emit docker docker:dangling-images "$dang" "cmd:docker image prune -f" "Untagged (dangling) images"
  if has orb; then
    local name
    while IFS= read -r name; do
      [ -n "$name" ] && emit review "review:orb-machine:$name" 0 none "OrbStack Linux machine $name" "orb delete $name"
    done < <(t 15 orb list -q 2>/dev/null)
    local od="$HOME/Library/Group Containers/HUAQ24HBR6.dev.orbstack"
    [ -d "$od" ] && emit info info:orbstack-disk "$(kb_of "$od")" none "OrbStack disk (all images, containers and machines)" "the docker and deep tiers free space here"
  fi
}

# ---------- dev: build and dependency folders in idle projects ----------
# Search roots: every visible folder in HOME except Library, Applications and media, or only the --root DIRs.
search_roots() {
  local d
  if [ -n "$ROOTS" ]; then printf '%s' "$ROOTS"; return; fi
  for d in "$HOME"/*/; do
    d=${d%/}
    [ -L "$d" ] && continue
    case "$(basename "$d")" in Library | Applications | Music | Movies | Pictures) continue ;; esac
    printf '%s\n' "$d"
  done
}
DEV_NAMES="node_modules target .venv venv .next .nuxt .turbo .nx .parcel-cache .svelte-kit .astro .expo .angular .pytest_cache .mypy_cache .ruff_cache .tox DerivedData .dart_tool .gradle"
find_named() { # ROOT NAME... -> paths (NUL), not descending into matches
  local root=$1; shift
  if has fd; then
    local re; re="^($(printf '%s|' "$@" | sed 's/|$//; s/\./\\./g'))$"
    fd -H -I -t d --prune "$re" "$root" -0 2>/dev/null
  else
    local args=() n
    for n in "$@"; do args+=(-o -name "$n"); done
    find "$root" -xdev -type d \( "${args[@]:1}" \) -print0 -prune 2>/dev/null
  fi
}
# last_active DIR -> epoch of the newest commit, index or HEAD change of its repo, else of its manifest.
last_active() {
  local dir=$1 gd ts best=0 f
  if gd=$(git -C "$dir" rev-parse --absolute-git-dir 2>/dev/null); then
    ts=$(git -C "$dir" log -1 --format=%ct 2>/dev/null); best=${ts:-0}
    for f in "$gd/index" "$gd/HEAD" "$gd/logs/HEAD"; do
      [ -e "$f" ] || continue
      ts=$(mtime "$f")
      [ "${ts:-0}" -gt "$best" ] && best=$ts
    done
  fi
  for f in "$dir" "$dir"/package.json "$dir"/Cargo.toml "$dir"/pyproject.toml "$dir"/requirements.txt "$dir"/build.gradle* ; do
    [ -e "$f" ] || continue
    ts=$(mtime "$f")
    [ "${ts:-0}" -gt "$best" ] && best=$ts
  done
  printf '%s\n' "$best"
}
# edited_since DIR: 0 when a file in DIR (3 levels, build folders left out) changed after the --days limit.
REF=""
edited_since() {
  [ -n "$REF" ] || return 1
  [ -n "$(find "$1" -maxdepth 3 \( -name node_modules -o -name target -o -name .git -o -name .venv -o -name venv \) -prune -o -type f -newer "$REF" -print 2>/dev/null | head -1)" ]
}
ref_file() { # SECONDS -> path of a new file whose mtime is SECONDS ago (empty on failure)
  local limit=$((NOW - $1)) f
  f=$(mktemp "${TMPDIR:-/tmp}/ps-cleanup-ref.XXXXXX") || return 0
  touch -d "@$limit" "$f" 2>/dev/null || touch -t "$(date -r "$limit" +%Y%m%d%H%M.%S)" "$f" 2>/dev/null || { rm -f "$f"; return 0; }
  printf '%s\n' "$f"
}
REF_TMP="" REF_6H="" REF_1H=""
make_ref() {
  REF=$(ref_file $((DAYS * 86400))); REF_TMP=$(ref_file $((TMP_DAYS * 86400)))
  REF_6H=$(ref_file 21600); REF_1H=$(ref_file 3600)
}
drop_ref() { local f; for f in "$REF" "$REF_TMP" "$REF_6H" "$REF_1H" "$OPEN_LIST"; do [ -n "$f" ] && rm -f "$f"; done; return 0; }
dev_ok() { # PATH -> 0 when the folder is a real build or dependency folder of a project
  local p=$1 n parent
  n=$(basename "$p"); parent=$(dirname "$p")
  case " $DEV_NAMES " in *" $n "*) ;; *) return 1 ;; esac
  # Tool installs, editor extensions, plugins and app data hold folders with the same names.
  case "$p/" in
    "$HOME"/.*/* | */Library/* | */.claude/plugins/* | */.vscode*/* | */.cursor/* | */site-packages/* | */lib/node_modules/*) return 1 ;;
  esac
  case "$n" in
    target) [ -e "$parent/Cargo.toml" ] || [ -e "$parent/pom.xml" ] || [ -e "$p/CACHEDIR.TAG" ] ;;
    .venv | venv) [ -e "$p/pyvenv.cfg" ] ;;
    .gradle) [ -e "$parent/settings.gradle" ] || [ -e "$parent/settings.gradle.kts" ] || [ -e "$parent/build.gradle" ] || [ -e "$parent/build.gradle.kts" ] ;;
    node_modules) [ -e "$parent/package.json" ] ;;
    *) return 0 ;;
  esac
}
DEV_ACTIVE=0
scan_dev() {
  local root p parent act age kb
  local limit=$((NOW - DAYS * 86400))
  while IFS= read -r root; do
    [ -d "$root" ] || continue
    # shellcheck disable=SC2086
    while IFS= read -r -d '' p; do
      p=${p%/}
      [ -L "$p" ] && continue
      dev_ok "$p" || continue
      parent=$(dirname "$p")
      act=$(last_active "$parent")
      if [ "$act" -gt "$limit" ] || edited_since "$parent"; then DEV_ACTIVE=$((DEV_ACTIVE + 1)); continue; fi
      kb=$(kb_of "$p")
      [ "${kb:-0}" -ge "$MIN_KB" ] || continue
      age=$(((NOW - act) / 86400))
      emit dev "dev:$(rel "$p")" "$kb" "rm:$p" "$(basename "$p") in $(rel "$parent"), idle $age days" "rebuilt by the next install or build"
    done < <(find_named "$root" $DEV_NAMES)
    # Agent worktrees that sit idle: the whole folder is a review item.
    while IFS= read -r -d '' p; do
      p=${p%/}
      [ "$(basename "$(dirname "$p")")" = ".claude" ] || continue
      for d in "$p"/*/; do
        [ -d "$d" ] || continue
        d=${d%/}
        act=$(last_active "$d")
        { [ "$act" -gt "$limit" ] || edited_since "$d"; } && continue
        kb=$(kb_of "$d")
        [ "${kb:-0}" -ge "$MIN_KB" ] || continue
        emit review "review:worktree:$(rel "$d")" "$kb" none "Idle agent worktree $(rel "$d"), $(((NOW - act) / 86400)) days (may hold uncommitted work)" "git -C $(q "$(dirname "$(dirname "$p")")") worktree remove $(q "$d")"
      done
    done < <(find_named "$root" worktrees)
  done < <(search_roots)
  if has mise; then
    emit tools tools:mise-prune 0 "cmd:mise prune --tools" "mise tool versions no tracked config uses (size unknown)" "mise installs them again when needed"
  fi
}

# ---------- review: only the user deletes these ----------
scan_review() {
  local p d n kb
  # Backups and leftovers by name, in visible folders and the dot folders that tools use.
  local pat='(backup|\.bak($|[-.])|\.old$|\.orig$)'
  while IFS= read -r root; do
    [ -d "$root" ] || continue
    if basename "$root" | grep -Eiq "$pat"; then
      mark "$root"
      add review "review:backup:$(rel "$root")" "$root" none "Backup or leftover: $(rel "$root")" "rm -rf $(q "$root")"
      continue
    fi
    if has fd; then
      while IFS= read -r -d '' p; do
        p=${p%/}
        handled "$p" && continue; mark "$p"
        kb=$(kb_of "$p"); [ "${kb:-0}" -ge "$MIN_KB" ] || continue
        emit review "review:backup:$(rel "$p")" "$kb" none "Backup or leftover: $(rel "$p")" "rm -rf $(q "$p")"
      done < <(fd -H -I --prune -i -E node_modules -E target -E .git "$pat" "$root" -0 2>/dev/null)
    else
      while IFS= read -r -d '' p; do
        kb=$(kb_of "$p"); [ "${kb:-0}" -ge "$MIN_KB" ] || continue
        emit review "review:backup:$(rel "$p")" "$kb" none "Backup or leftover: $(rel "$p")" "rm -rf $(q "$p")"
      done < <(find "$root" -xdev \( -name node_modules -o -name .git -o -name target \) -prune -o \
        \( -iname '*backup*' -o -name '*.bak' -o -name '*.bak-*' -o -name '*.bak.*' -o -name '*.old' -o -name '*.orig' \) -print0 -prune 2>/dev/null)
    fi
  done < <(search_roots)
  for d in "$HOME" "$HOME/.local/share" "$HOME/.local/bin" "$HOME/.config"; do
    for p in "$d"/.*bak* "$d"/*.bak* "$d"/*.old "$d"/.*.old "$d"/*backup*; do
      [ -e "$p" ] || continue
      handled "$p" && continue; mark "$p"
      kb=$(kb_of "$p"); [ "${kb:-0}" -ge "$MIN_KB" ] || continue
      emit review "review:backup:$(rel "$p")" "$kb" none "Backup or leftover: $(rel "$p")" "rm -rf $(q "$p")"
    done
  done
  add review review:device-backups "$APPSUP/MobileSync/Backup" none "iPhone and iPad backups" "Finder > your device > Manage Backups"
  # Virtual machines.
  for d in "$HOME/.tart/vms"/*/; do
    [ -d "$d" ] && add review "review:vm:tart:$(basename "$d")" "$d" none "Tart VM $(basename "$d")" "tart delete $(basename "$d")"
  done
  for d in "$HOME/Library/Containers/com.utmapp.UTM/Data/Documents"/*.utm; do
    [ -d "$d" ] && add review "review:vm:utm:$(basename "$d")" "$d" none "UTM VM $(basename "$d" .utm)" "delete it in UTM"
  done
  for d in "$HOME/Parallels" "$HOME/Virtual Machines.localized" "$HOME/VirtualBox VMs" "$HOME/VMs"; do
    add review "review:vm:$(basename "$d")" "$d" none "Virtual machines in $(rel "$d")" "delete the VM in its app"
  done
  # Models.
  add review review:models:ollama "$HOME/.ollama/models" none "Ollama models" "ollama list, then ollama rm <name>"
  add review review:models:huggingface "$XDGC/huggingface" none "Hugging Face models and datasets" "hf cache delete"
  for n in whisper torch chroma lm-studio; do
    add review "review:models:$n" "$XDGC/$n" none "$n models" "rm -rf $(q "$XDGC/$n")"
  done
  add review review:models:lmstudio "$HOME/.lmstudio/models" none "LM Studio models" "delete them in LM Studio"
  # Toolchains that are not the default.
  if has rustup; then
    local def; def=$(rustup default 2>/dev/null | awk '{print $1}')
    for d in "${RUSTUP_HOME:-$HOME/.rustup}/toolchains"/*/; do
      [ -d "$d" ] || continue
      n=$(basename "$d")
      [ "$n" = "$def" ] && continue
      add review "review:rustup:$n" "$d" none "Rust toolchain $n (not the default; a project may pin it)" "rustup toolchain uninstall $n"
    done
  fi
  # Claude Code transcripts.
  add review review:claude-transcripts "$HOME/.claude/projects" none "Claude Code session transcripts" "set cleanupPeriodDays in ~/.claude/settings.json"
  # Big files in Downloads.
  if [ -d "$HOME/Downloads" ]; then
    while IFS= read -r -d '' p; do
      add review "review:download:$(basename "$p")" "$p" none "Download: $(basename "$p")" "rm -rf $(q "$p")"
    done < <(find "$HOME/Downloads" -mindepth 1 -maxdepth 1 -print0 2>/dev/null)
  fi
  # Time Machine snapshots on this disk (macOS).
  if has tmutil; then
    n=$(t 20 tmutil listlocalsnapshots / 2>/dev/null | grep -c 'com.apple')
    [ "${n:-0}" -gt 0 ] && emit review review:tm-snapshots 0 none "$n local Time Machine snapshots" "sudo tmutil thinlocalsnapshots / 999999999999 4"
  fi
  # System places: need sudo, so they are only listed.
  for p in /Library/Caches /private/var/db/diagnostics /Library/Logs /private/var/log; do
    [ -d "$p" ] && add review "review:system:$p" "$p" none "System folder $p (needs sudo)" "sudo rm -rf $(q "$p")/*"
  done
  if [ -d /Library/Developer/CoreSimulator ] && has xcrun; then
    add review review:system:sim-runtimes /Library/Developer/CoreSimulator none "Simulator runtimes" "xcrun simctl runtime list, then xcrun simctl runtime delete <id>"
  fi
}

# ---------- info: the biggest folders, so nothing big hides ----------
# The du of all home takes minutes, so it starts first and runs while the other stages work.
INFO_PID=""
start_info() {
  [ "$QUICK" = 1 ] && return 0
  local p
  ( du -x -k -d 1 "$HOME"
    for p in "$APPSUP" "$HOME/Library/Containers" "$HOME/Library/Group Containers"; do
      [ -d "$p" ] && du -x -k -d 1 "$p"
    done ) >"$OUT.du" 2>/dev/null &
  INFO_PID=$!
}
scan_info() {
  [ -n "$INFO_PID" ] || return 0
  wait "$INFO_PID"
  local kb p parent
  while IFS=$'\t' read -r kb p; do
    [ "${kb:-0}" -ge 1048576 ] || continue
    case "$p" in "$HOME" | "$APPSUP" | "$HOME/Library/Containers" | "$HOME/Library/Group Containers") continue ;; esac
    parent=$(dirname "$p")
    if [ "$parent" = "$HOME" ]; then
      emit info "info:big:$(rel "$p")" "$kb" none "Big folder $(rel "$p")" "look inside: du -sh $(q "$p")/* | sort -rh | head"
    else
      emit info "info:big:$(rel "$p")" "$kb" none "Big app data $(rel "$p")" "clean it in its app"
    fi
  done <"$OUT.du"
  rm -f "$OUT.du"
}

# ---------- report ----------
report() { # FILE
  local f=$1 tier total n
  echo "Scan: $2"
  echo "Free disk: $(df -h "$HOME" | awk 'NR==2{print $4}')"
  for tier in $TIER_ORDER; do
    n=$(awk -F'\t' -v t="$tier" '$1==t' "$f" | wc -l | tr -d ' ')
    [ "$n" -gt 0 ] || continue
    total=$(awk -F'\t' -v t="$tier" '$1==t{s+=$3} END{print s+0}' "$f")
    echo
    echo "== $tier: $n items, $(human "$total") =="
    awk -F'\t' -v t="$tier" '$1==t' "$f" | sort -t$'\t' -k3,3nr | head -20 | while IFS=$'\t' read -r _ id kb _ what how; do
      if [ -n "$how" ] && { [ "$tier" = review ] || [ "$tier" = info ]; }; then
        printf '%8s  %s  [%s]\n          how: %s\n' "$(human "$kb")" "$what" "$id" "$how"
      else
        printf '%8s  %s  [%s]\n' "$(human "$kb")" "$what" "$id"
      fi
    done
    [ "$n" -gt 20 ] && echo "   ... and $((n - 20)) more in the scan file"
  done
  echo
  [ "$DEV_ACTIVE" -gt 0 ] && echo "dev: $DEV_ACTIVE build folders skipped because their project changed in the last $DAYS days."
  for tier in $CLEANABLE; do
    total=$(awk -F'\t' -v t="$tier" '$1==t{s+=$3} END{print s+0}' "$f")
    printf 'can free %-8s %s\n' "$tier:" "$(human "$total")"
  done
}

cmd_scan() {
  mkdir -p "$STATE_DIR" && chmod 700 "$STATE_DIR"
  case "$OUT" in '' | /*) ;; *) OUT="$PWD/$OUT" ;; esac
  make_ref
  [ -n "$OUT" ] || OUT="$STATE_DIR/scan-$(date +%Y%m%d-%H%M%S).tsv"
  TMP="$OUT.part"; : >"$TMP"
  printf '# ps-cleanup scan %s days=%s min_kb=%s\n' "$NOW" "$DAYS" "$MIN_KB" >"$TMP"
  local s st
  start_info
  for s in cache appcache tmp trash docker dev review info; do
    [ "$s" = info ] && [ "$QUICK" = 1 ] && continue
    st=$(date +%s); "scan_$s"
    echo "scanned $s in $(($(date +%s) - st))s" >&2
  done
  mv "$TMP" "$OUT"
  ln -sf "$OUT" "$STATE_DIR/last-scan.tsv"
  grep -v '^#' "$OUT" >"$OUT.body"; report "$OUT.body" "$OUT"; rm -f "$OUT.body"
  drop_ref
}

# ---------- clean ----------
app_running() { # APP folder name -> 0 when a process of that app runs
  local a=$1
  case "$a" in
    Code) a="Visual Studio Code" ;;
    Google) a="Google Chrome" ;;
    BraveSoftware) a="Brave Browser" ;;
    Microsoft*) a="Microsoft Edge" ;;
    *.*) a=$(printf '%s' "$a" | awk -F. '{print $(NF-1)}') ;;
  esac
  pgrep -if "/${a}[^/]*\.app/" >/dev/null 2>&1
}
# The clean step trusts nothing in the scan file: each action must match what the scan itself makes.
CMD_ALLOW="brew cleanup --prune=all -s|pnpm store prune|uv cache clean|npm cache clean --force|go clean -cache|go clean -modcache|mise cache clear|docker container prune -f|docker builder prune -af|docker image prune -f|docker image prune -af|docker volume prune -af|mise prune --tools"
real_parent() { (cd "$(dirname "$1")" 2>/dev/null && pwd -P); }
action_ok() { # TIER KIND ARG -> 0 when this action is one the scan makes for this tier
  local tier=$1 kind=$2 p=$3 n parent ch
  if [ "$kind" = cmd ]; then
    case "|$CMD_ALLOW|" in *"|$p|"*) return 0 ;; esac
    return 1
  fi
  case "$p" in *"/../"* | *"/./"* | */.. | */.) return 1 ;; esac
  if [ "$tier:$kind" = tmp:rm ]; then
    [ -e "$p" ] && [ "$(real_parent "$p")" = "$(dirname "$p")" ] && tmp_ok "$p"
    return
  fi
  case "$p" in "$HOME"/?*) ;; *) return 1 ;; esac
  [ -e "$p" ] && [ ! -L "$p" ] || return 1
  # No link anywhere above the path.
  [ "$(real_parent "$p")" = "$(dirname "$p")" ] || return 1
  n=$(basename "$p"); parent=$(dirname "$p"); ch="${CARGO_HOME:-$HOME/.cargo}"
  case "$tier:$kind" in
    dev:rm) dev_ok "$p" ;;
    cache:rm) case "$parent" in "$LIBC/ms-playwright" | "$XDGC/ms-playwright") case "$n" in *-[0-9]*) return 0 ;; esac ;; esac; return 1 ;;
    cache:rmc)
      case "$p" in
        "$LIBC"/com.apple.*) return 1 ;;
        "$HOME/.npm/_cacache" | "$HOME/.npm/_npx" | "$HOME/.yarn/berry/cache" | "$HOME/.bun/install/cache" | \
          "$ch/registry/cache" | "$ch/registry/src" | "$ch/git/checkouts" | "$HOME/.gradle/caches" | "$HOME/.m2/repository" | \
          "$HOME/Library/Developer/Xcode/DerivedData" | "$HOME/Library/Developer/Xcode/iOS DeviceSupport" | \
          "$HOME/Library/Developer/CoreSimulator/Caches" | "$HOME/Library/Logs") return 0 ;;
      esac
      [ "$parent" = "$LIBC" ] || [ "$parent" = "$XDGC" ] ;;
    appcache:rmc)
      case "$p" in "$APPSUP"/*) ;; *) return 1 ;; esac
      case "$n" in Cache | "Code Cache" | GPUCache | CachedData | DawnGraphiteCache | DawnWebGPUCache | GraphiteDawnCache | ShaderCache | component_crx_cache) return 0 ;; esac
      return 1 ;;
    trash:rmc) [ "$p" = "$HOME/.Trash" ] || [ "$p" = "$HOME/.local/share/Trash" ] ;;
    *) return 1 ;;
  esac
}
cmd_clean() {
  local tiers=$1 only=$2 scan=$3 yes=$4
  [ -n "$tiers" ] || die "name the tiers: --tier cache,docker,dev (see: cleanup.sh tiers)"
  [ -e "$scan" ] || die "no scan file at $scan; run: cleanup.sh scan"
  local head ts; head=$(head -1 "$scan"); ts=$(printf '%s' "$head" | awk '{print $4}')
  [ $((NOW - ${ts:-0})) -le 86400 ] || die "the scan is older than one day; run: cleanup.sh scan"
  local scan_days; scan_days=$(printf '%s' "$head" | sed -n 's/.*days=\([0-9]*\).*/\1/p'); DAYS=${scan_days:-$DAYS}
  local t; for t in $(printf '%s' "$tiers" | tr ',' ' '); do
    case " $CLEANABLE " in *" $t "*) ;; *) die "tier '$t' cannot be cleaned (allowed: $CLEANABLE)" ;; esac
  done
  make_ref
  set_tmp_roots; live_sessions
  case ",$tiers," in *,tmp,*) set_open_list || die "lsof is missing, so the tmp tier cannot be checked" ;; esac
  local before; before=$(df -k "$HOME" | awk 'NR==2{print $4}')
  local tier id kb act what how extra kind arg done_n=0 skip_n=0 fail_n=0 planned=0
  while IFS=$'\t' read -r tier id kb act what how extra; do
    case "$tier" in '#'*) continue ;; esac
    if [ -n "${extra:-}" ] || [ -z "${act:-}" ]; then echo "SKIP a broken scan line"; skip_n=$((skip_n + 1)); continue; fi
    case "$kb" in '' | *[!0-9]*) echo "SKIP $id: broken size in the scan file"; skip_n=$((skip_n + 1)); continue ;; esac
    case ",$tiers," in *",$tier,"*) ;; *) continue ;; esac
    if [ -n "$only" ]; then case ",$only," in *",$id,"*) ;; *) continue ;; esac; fi
    kind=${act%%:*}; arg=${act#*:}
    if ! action_ok "$tier" "$kind" "$arg"; then
      echo "SKIP $id: not an action this script makes for $tier, or the path is gone or behind a link"; skip_n=$((skip_n + 1)); continue
    fi
    planned=$((planned + kb))
    if [ "$tier" = appcache ]; then
      local app=${id#appcache:}; app=${app%%/*}
      if app_running "$app"; then echo "SKIP $id: $app is running; quit it and run again"; skip_n=$((skip_n + 1)); continue; fi
    fi
    if [ "$tier" = dev ] && [ "$kind" = rm ]; then
      local act_ts; act_ts=$(last_active "$(dirname "$arg")")
      if [ "$act_ts" -gt $((NOW - DAYS * 86400)) ] || edited_since "$(dirname "$arg")"; then echo "SKIP $id: the project changed since the scan"; skip_n=$((skip_n + 1)); continue; fi
    fi
    if [ "$yes" != 1 ]; then
      printf 'WOULD %-5s %8s  %s\n' "$kind" "$(human "$kb")" "$what"
      continue
    fi
    case "$kind" in
      rm) rm -rf -- "$arg" 2>/dev/null ;;
      rmc) find "$arg" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} + 2>/dev/null ;;
      cmd) bash -c "$arg" </dev/null >/dev/null 2>&1 ;;
      *) echo "SKIP $id: nothing to run"; skip_n=$((skip_n + 1)); continue ;;
    esac
    if [ $? -eq 0 ]; then echo "OK   $(human "$kb")  $what"; done_n=$((done_n + 1))
    else echo "FAIL $id: '$act' did not finish cleanly (some files may be in use or read-only)"; fail_n=$((fail_n + 1)); fi
  done <"$scan"
  local after; after=$(df -k "$HOME" | awk 'NR==2{print $4}')
  echo
  if [ "$yes" = 1 ]; then
    echo "done $done_n, skipped $skip_n, failed $fail_n"
    echo "free disk before $(human "$before"), after $(human "$after"), freed $(human $((after - before)))"
  else
    echo "dry run: would free up to $(human "$planned"). Add --yes to clean."
  fi
  drop_ref
}

cmd_tiers() {
  cat <<'EOF'
cache     tool caches (Homebrew, pnpm, uv, npm, Cargo, Go, pip, Playwright, ~/Library/Caches, ~/.cache)
appcache  browser-engine caches inside app data (skipped while the app runs)
trash     the Trash (gone for good)
docker    Docker/OrbStack stopped containers, untagged images, build cache
deep      Docker/OrbStack images and volumes no container uses (volume data is lost)
dev       node_modules, target, .venv and other build folders of projects idle for --days
tools     mise tool versions no tracked config uses (mise prune)
tmp       old files in /tmp and $TMPDIR (7 days), Claude temp of closed sessions (1 hour), Claude leftovers (6 hours)
review    backups, VMs, models, old toolchains, worktrees, downloads, system folders: listed only
info      the biggest folders: listed only
EOF
}

main() {
  local sub=${1:-}; [ $# -gt 0 ] && shift
  local tiers="" only="" scan="$STATE_DIR/last-scan.tsv" yes=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --days) DAYS=${2:?}; shift 2 ;;
      --min-mb) MIN_KB=$((${2:?} * 1024)); shift 2 ;;
      --root)
        r=$(cd "${2:?}" 2>/dev/null && pwd -P) || die "--root $2 is not a folder"
        case "$r" in "$HOME"/.*) die "--root must not be a dot folder (tools live there)" ;; "$HOME"/?*) ;; *) die "--root must be a folder inside home, not home itself" ;; esac
        ROOTS="$ROOTS$r"$'\n'; shift 2 ;;
      --quick) QUICK=1; shift ;;
      --out) OUT=${2:?}; shift 2 ;;
      --tier) tiers=${2:?}; shift 2 ;;
      --only) only=${2:?}; shift 2 ;;
      --scan) scan=${2:?}; shift 2 ;;
      --yes) yes=1; shift ;;
      *) die "unknown option $1" ;;
    esac
  done
  case "$DAYS" in '' | *[!0-9]*) die "--days needs a number" ;; esac
  case "$sub" in
    scan) cmd_scan ;;
    clean) cmd_clean "$tiers" "$only" "$scan" "$yes" ;;
    tiers) cmd_tiers ;;
    *) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
  esac
}
main "$@"
