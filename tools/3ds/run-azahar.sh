#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

usage() {
  cat <<'USAGE'
tools/3ds/run-azahar.sh [--interactive | --seconds N] [--shots "T1 T2 ..."] [--keys "T:BUTTON ..."] [--taps "T:X,Y ..."]
                        [--out dir] [--new-3ds] [--console-speed] [--cpu-clock N] [--keep-user] [--azahar path]
                        Game.3dsx|Game.cia

tools/3ds/run-azahar.sh --locate [--azahar path]

Boots a game in Azahar on Linux or macOS, as an Old 3DS unless --new-3ds.
  <out>/debug.txt    the game's svcOutputDebugString lines (the engine log)
  <out>/azahar.log   Azahar's whole log
--interactive play until Azahar closes, without timed screenshots
--seconds    run for N whole seconds (at least 2, default 10) from launch on Linux or the first frame on macOS
--shots      macOS only: save both screens at each whole second below N (default N/2 and N-1)
             <out>/<T>s-top.png (400x240), <out>/<T>s-bottom.png (320x240), <T>s-window.png if a shot fails
--keys       presses buttons, each "T:BUTTON[+BUTTON...][/HOLD]": T seconds into the game, held HOLD seconds
             (default 0.15), both counted in frames at 60 a second, so a slow frame delays later presses.
             The game must be built with replay (build-3dsx.sh --replay, or EMBER_3DS_REPLAY=1 for ember package).
             Buttons: a b x y l r zl zr start select, up down left right (the D-pad), cup cdown cleft cright
             (the Circle Pad). E.g. "8:start 10:a 12:cdown/1.5". The engine reads them from the SD card,
             so presses need no window focus; debug.txt logs each as it starts
--taps       touches the bottom screen, each "T:X,Y[/HOLD]": pixel X,Y of the 320x240 screen T seconds after
             launch on Linux or the first frame on macOS, held HOLD seconds (default 0.15). Taps use wall time.
             The taps reach the game through Azahar's touch input (a cemuhook UDP touchpad), as a finger
             would. <out>/taps.txt logs each as it lands
--out        output directory (default out/3ds/azahar/<game name>)
--console-speed
             runs the CPU and GPU at about the console's speed: Azahar's CPU clock at 40 % as an Old 3DS and
             at 120 % with --new-3ds, plus Azahar's 3DS GPU timings. Azahar counts no cache misses and leaves a
             New 3DS at 268 MHz, so its default is faster than an Old 3DS and slower than a New 3DS. The
             percentages are estimates. Keys count frames, so they still land
--cpu-clock  sets Azahar's CPU clock to N percent (5 to 400) instead, for example to match a log from a console
--keep-user  keep Azahar's user directories (config, sdmc) in <out>/user
--azahar     Azahar's binary, or Azahar.app on macOS (default $AZAHAR, then azahar on PATH, then the usual
             install places)
--locate     prints the Azahar binary that a run would use, or fails when there is none

Package the game first: ember package --target 3ds (EMBER_3DS_CIA=1 adds the .cia, EMBER_3DS_REPLAY=1 lets --keys
work), or tools/3ds/build-3dsx.sh.
Azahar runs from a fresh user directory with a copy of your Azahar config, so your own settings and
saves stay untouched. A .cia is installed into that directory first. On macOS, timed runs and taps
need Screen Recording permission for the terminal and swiftc (Xcode Command Line Tools).
USAGE
  exit "${1:-0}"
}

die() { echo "run-azahar.sh: $*" >&2; exit 1; }

os="$(uname -s)"

app_binary() {
  local path="${1%/}"
  [[ "$path" == /* ]] || path="$PWD/$path"
  [[ "$path" == *.app ]] && path="$path/Contents/MacOS/azahar"
  printf '%s\n' "$path"
}

locate_azahar() {
  local given="$1" candidate
  if [ -n "$given" ]; then
    candidate="$(app_binary "$given")"
    [ -x "$candidate" ] && [ -f "$candidate" ] || die "no Azahar binary at $given"
    printf '%s\n' "$candidate"
    return
  fi
  if candidate="$(type -P azahar)"; then
    app_binary "$candidate"
    return
  fi
  local places=()
  case "$os" in
    Darwin) places=("/Applications/Azahar.app" "$HOME/Applications/Azahar.app") ;;
    Linux) places=("$HOME/.local/bin/azahar" "$HOME/Applications/azahar.AppImage" "/opt/azahar/azahar") ;;
  esac
  for place in ${places[@]+"${places[@]}"}; do
    candidate="$(app_binary "$place")"
    if [ -x "$candidate" ] && [ -f "$candidate" ]; then
      printf '%s\n' "$candidate"
      return
    fi
  done
  die "no Azahar: set AZAHAR or pass --azahar, put azahar on PATH, or install it in ${places[*]:-a usual place}"
}

user_config() {
  local xdg="${XDG_CONFIG_HOME:-$HOME/.config}/azahar-emu/qt-config.ini"
  if [ "$os" = Darwin ] && [ -z "${XDG_CONFIG_HOME:-}" ]; then
    printf '%s\n' "$HOME/Library/Application Support/Azahar/config/qt-config.ini"
  else
    printf '%s\n' "$xdg"
  fi
}

whole_seconds() {
  local name="$1" value="$2"
  [[ "$value" =~ ^[0-9]+$ ]] || die "$name takes whole seconds, not '$value'"
  printf '%s\n' "$((10#$value))"
}

seconds=""
shots_arg=""
interactive=0
keys=""
taps=""
out=""
new3ds=false
console_speed=false
cpu_clock=""
keep_user=0
azahar_arg="${AZAHAR:-}"
locate=0
game=""
while [ $# -gt 0 ]; do
  case "$1" in
    --interactive) interactive=1; shift ;;
    --seconds) seconds="${2:?--seconds needs a number}"; shift 2 ;;
    --shots) shots_arg="${2:?--shots needs a list}"; shift 2 ;;
    --keys) keys="${2:?--keys needs a list}"; shift 2 ;;
    --taps) taps="${2:?--taps needs a list}"; shift 2 ;;
    --out) out="${2:?--out needs a directory}"; shift 2 ;;
    --new-3ds) new3ds=true; shift ;;
    --console-speed) console_speed=true; shift ;;
    --cpu-clock) cpu_clock="${2:?--cpu-clock needs a percentage}"; shift 2 ;;
    --keep-user) keep_user=1; shift ;;
    --azahar) azahar_arg="${2:?--azahar needs a path}"; shift 2 ;;
    --locate) locate=1; shift ;;
    -h|--help) usage 0 ;;
    -*) echo "run-azahar.sh: unknown argument '$1'" >&2; usage 2 ;;
    *) game="$(realpath "$1")"; shift ;;
  esac
done

bin="$(locate_azahar "$azahar_arg")"
if [ "$locate" = 1 ]; then
  printf '%s\n' "$bin"
  exit 0
fi

[ -n "$game" ] || die "give a .3dsx or .cia"
[ -f "$game" ] || die "no $game"
case "$game" in *.3dsx | *.cia) ;; *) die "$game is not a .3dsx or .cia" ;; esac
command -v python3 >/dev/null || die "the runner needs python3 on PATH"
command -v perl >/dev/null || die "saving the logs needs perl on PATH"

if [ "$interactive" = 1 ]; then
  [ -z "$seconds$shots_arg" ] || die "--interactive cannot be used with --seconds or --shots"
else
  seconds="${seconds:-10}"
fi
capture_supported=0
[ "$os" = Darwin ] && capture_supported=1

shots=()
if [ -n "$seconds" ]; then
  seconds="$(whole_seconds --seconds "$seconds")"
  [ "$seconds" -ge 2 ] || die "--seconds must be at least 2"
  if [ -z "$shots_arg" ] && [ "$capture_supported" = 1 ]; then
    shots_arg="$((seconds / 2)) $((seconds - 1))"
  fi
fi
if [ -n "$shots_arg" ]; then
  [ "$capture_supported" = 1 ] || die "--shots: screen capture is macOS-only and not supported on $os"
  read -ra requested <<<"$shots_arg"
  [ "${#requested[@]}" -gt 0 ] || die "--shots needs at least one time"
  for t in "${requested[@]}"; do
    t="$(whole_seconds --shots "$t")"
    [ "$t" -lt "$seconds" ] || die "--shots: $t s is not before the end of the ${seconds} s run"
    shots+=("$t")
  done
  sorted=()
  while IFS= read -r t; do sorted+=("$t"); done < <(printf '%s\n' "${shots[@]}" | sort -nu)
  shots=("${sorted[@]}")
fi

if [ -n "$cpu_clock" ]; then
  [[ "$cpu_clock" =~ ^[0-9]+$ ]] && [ "$cpu_clock" -ge 5 ] && [ "$cpu_clock" -le 400 ] || die "--cpu-clock takes 5 to 400"
elif [ "$console_speed" = true ]; then
  cpu_clock=40; [ "$new3ds" = true ] && cpu_clock=120
fi
name="$(basename "${game%.*}")"
[ -n "$out" ] || out="$root/out/3ds/azahar/$name"
mkdir -p "$out"
out="$(realpath "$out")"

find_frame=0
if [ "${#shots[@]}" -gt 0 ] || { [ -n "$taps" ] && [ "$capture_supported" = 1 ]; }; then
  find_frame=1
fi

capture=""
if [ "$find_frame" = 1 ]; then
  command -v swiftc >/dev/null || die "screen capture needs swiftc (xcode-select --install)"
  cache="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/azahar-capture"
  source_hash="$(shasum "$root/tools/3ds/azahar-capture.swift" | cut -c1-12)"
  capture="$cache/azahar-capture-$source_hash"
  if [ ! -x "$capture" ]; then
    mkdir -p "$cache"
    building="$(mktemp "$cache/building.XXXXXX")"
    swiftc -O -o "$building" "$root/tools/3ds/azahar-capture.swift" || { rm -f "$building"; die "could not build azahar-capture"; }
    mv -f "$building" "$capture"
    for old in "$cache"/azahar-capture-*; do
      [ "$old" = "$capture" ] || rm -f "$old"
    done
  fi
fi

run="$(mktemp -d "${TMPDIR:-/tmp}/run-azahar.XXXXXX")"
pid=""
touch_pid=""
cleanup() {
  if [ -n "$touch_pid" ]; then
    kill "$touch_pid" 2>/dev/null || true
    wait "$touch_pid" 2>/dev/null || true
    touch_pid=""
  fi
  if [ -n "$pid" ]; then
    if kill "$pid" 2>/dev/null; then
      for _ in 1 2 3 4 5 6; do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
      kill -9 "$pid" 2>/dev/null || true
    fi
    if [ "$os" != Darwin ]; then wait "$pid" 2>/dev/null || true; fi
    pid=""
  fi
  # Azahar's log file is only flushed on errors, so the log comes from its console output.
  if [ -f "$run/console.log" ]; then
    perl -pe 's/\e\[[0-9;]*m//g' "$run/console.log" >"$out/azahar.log" ||
      echo "run-azahar.sh: could not write $out/azahar.log" >&2
    perl -ne 'print "$1\n" if /Debug\.Emulated <Debug> \S+:\d+: (.*?)\s*$/' "$out/azahar.log" >"$out/debug.txt" ||
      echo "run-azahar.sh: could not write $out/debug.txt" >&2
  fi
  if [ "$keep_user" = 1 ] && [ -d "$run/data" ]; then
    { rm -rf "$out/user" && mkdir -p "$out/user" && mv "$run/data" "$run/config" "$out/user/"; } ||
      echo "run-azahar.sh: could not keep the user directories in $out/user" >&2
  fi
  rm -rf "$run"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Azahar on macOS uses the XDG directories instead of ~/Library/Application Support/Azahar when one
# of them exists (it changes into its bundle at start, so ./user does not work).
xdg=("XDG_DATA_HOME=$run/data" "XDG_CONFIG_HOME=$run/config" "XDG_CACHE_HOME=$run/cache")
mkdir -p "$run/data/azahar-emu/sdmc/3ds" "$run/config/azahar-emu" "$run/cache/azahar-emu"
# libctru's NDSP loads the DSP firmware from here; Azahar's HLE DSP ignores its content.
printf 'ember run-azahar placeholder\n' >"$run/data/azahar-emu/sdmc/3ds/dspfirm.cdc"
if [ -n "$keys" ]; then
  python3 -I - "$keys" >"$run/data/azahar-emu/sdmc/3ds/ember-input.txt" <<'PY' || exit 1
import re, sys
buttons = set("a b x y l r zl zr start select up down left right cup cdown cleft cright".split())
for press in sys.argv[1].split():
    m = re.fullmatch(r"(\d+(?:\.\d+)?):([a-z+]+)(?:/(\d+(?:\.\d+)?))?", press)
    if not m or not set(m[2].split("+")) <= buttons:
        sys.exit(f"run-azahar.sh: --keys: '{press}' is not T:BUTTON[+BUTTON...][/HOLD]")
    print(round(float(m[1]) * 60), m[2], max(1, round(float(m[3] or 0.15) * 60)))
PY
fi
touch_port=""
if [ -n "$taps" ]; then
  python3 -I "$root/tools/3ds/azahar-touch.py" --port-file "$run/touch-port" --start-file "$run/first-frame" \
    --log "$out/taps.txt" "$taps" &
  touch_pid=$!
  for _ in $(seq 50); do
    [ -f "$run/touch-port" ] && break
    kill -0 "$touch_pid" 2>/dev/null || break
    sleep 0.1
  done
  [ -f "$run/touch-port" ] || die "the touch server did not start"
  touch_port="$(cat "$run/touch-port")"
fi
base_config="$(user_config)"
[ -f "$base_config" ] || base_config=/dev/null
python3 -I - "$base_config" "$run/config/azahar-emu/qt-config.ini" "$new3ds" "$touch_port" "$cpu_clock" "$console_speed" <<'PY'
import sys
base, dest, new3ds, touch_port, cpu_clock, console_speed = sys.argv[1:]
# Each override also sets key\default=false, or Azahar ignores the value.
overrides = {
    "System": {"is_new_3ds": new3ds},
    "Miscellaneous": {"log_filter": "*:Info Debug.Emulated:Debug", "check_for_update_on_start": "false"},
    "Renderer": {"bg_red": "1", "bg_green": "0", "bg_blue": "1", "resolution_factor": "1"},
    "Layout": {"layout_option": "0", "swap_screen": "false", "upright_screen": "false", "filter_mode": "false"},
    "UI": {"confirmClose": "false", "showStatusBar": "false", "singleWindowMode": "true", "fullscreen": "false",
           "pauseWhenInBackground": "false", "firstStart": "false", "showConsole": "true"},
    "Audio": {"volume": "0"},
    "Data%20Storage": {"use_custom_storage": "false"},
    "Debugging": {"use_gdbstub": "false"},
}
if cpu_clock:
    overrides["Core"] = {"cpu_clock_percentage": cpu_clock}
if console_speed == "true":
    overrides["Renderer"]["simulate_3ds_gpu_timings"] = "true"
if touch_port:
    # The first input profile reads the touch screen from the touch server when no mouse is down.
    overrides["Controls"] = {
        "profile": "0", "profiles\\size": "1", "profiles\\1\\use_touchpad": "true",
        "profiles\\1\\controller_touch_device": '"engine:cemuhookudp,min_x:0,min_y:0,max_x:3200,max_y:2400"',
        "profiles\\1\\udp_input_address": "127.0.0.1", "profiles\\1\\udp_input_port": touch_port,
        "profiles\\1\\udp_pad_index": "0",
    }
sections, order, current = {}, [], None
with open(base, encoding="utf-8", errors="surrogateescape") as f:
    text = f.read()
for line in text.splitlines():
    if line.startswith("[") and line.endswith("]"):
        current = line[1:-1]
        if current not in sections:
            sections[current] = []
            order.append(current)
    elif current is not None and line.strip():
        sections[current].append(line)
for section, values in overrides.items():
    if section not in sections:
        sections[section] = []
        order.append(section)
    keys = set(values) | {k + "\\default" for k in values}
    lines = [l for l in sections[section] if l.split("=", 1)[0] not in keys]
    for key, value in values.items():
        lines += [f"{key}={value}", f"{key}\\default=false"]
    sections[section] = lines
with open(dest, "w", encoding="utf-8", errors="surrogateescape") as f:
    for section in order:
        f.write(f"[{section}]\n" + "".join(l + "\n" for l in sections[section]) + "\n")
PY

boot="$game"
if [[ "$game" == *.cia ]]; then
  env "${xdg[@]}" "$bin" -i "$game" >"$out/install.log" 2>&1 || die "Azahar could not install $game (see $out/install.log)"
  # find fails when the install made no title folder, which pipefail would turn into a silent exit.
  boot="$(find "$run/data/azahar-emu/sdmc/Nintendo 3DS" -path '*/title/00040000/*/content/*.app' -print 2>/dev/null | head -1 || true)"
  [ -n "$boot" ] || die "no installed application after installing $game (see $out/install.log)"
fi

rm -f "$out"/*s-top.png "$out"/*s-bottom.png "$out"/*s-window.png "$out/azahar.log" "$out/debug.txt" "$out/taps.txt"
if [ "$os" = Darwin ]; then
  (env "${xdg[@]}" "$bin" "$boot" </dev/null >/dev/null 2>"$run/console.log" & echo $! >"$run/pid")
  pid="$(cat "$run/pid")"
else
  env "${xdg[@]}" "$bin" "$boot" </dev/null >/dev/null 2>"$run/console.log" &
  pid=$!
fi
start=$SECONDS
mode=Old; [ "$new3ds" = true ] && mode=New
speed=""; [ -n "$cpu_clock" ] && speed=", CPU clock $cpu_clock %"; [ "$console_speed" = true ] && speed="$speed, 3DS GPU timings"
echo "==> Azahar ($mode 3DS$speed) pid $pid: $game${seconds:+ for ${seconds}s}"

running() { kill -0 "$pid" 2>/dev/null; }

if [ "$find_frame" = 1 ]; then
  while :; do
    status=0
    "$capture" "$pid" "$run" 2>"$run/capture.err" || status=$?
    [ "$status" = 0 ] && break
    [ "$status" = 3 ] || die "screen capture failed: $(cat "$run/capture.err")"
    running || die "Azahar exited before the first frame (see $out/azahar.log)"
    [ $((SECONDS - start)) -lt 60 ] || die "no frame in 60 s (see $out/azahar.log)"
    sleep 0.3
  done
  echo "==> first frame after $((SECONDS - start)) s"
  start=$SECONDS
fi
: >"$run/first-frame"

failed=0
for t in ${shots[@]+"${shots[@]}"}; do
  while [ $((SECONDS - start)) -lt "$t" ] && running; do sleep 0.2; done
  running || break
  rm -f "$run"/window-*.png
  if "$capture" "$pid" "$run" "$out/${t}s"; then
    echo "==> $out/${t}s-top.png, ${t}s-bottom.png"
  else
    cp "$run"/window-*.png "$out/${t}s-window.png" 2>/dev/null || true
    failed=1
  fi
done
if [ -n "$seconds" ]; then
  while [ $((SECONDS - start)) -lt "$seconds" ] && running; do sleep 0.2; done
  if ! running; then
    echo "run-azahar.sh: Azahar exited after $((SECONDS - start)) s of ${seconds} s" >&2
    failed=1
  fi
elif [ "$os" = Darwin ]; then
  while running; do sleep 0.5; done
else
  wait "$pid" || failed=$?
  pid=""
  if [ "$failed" != 0 ]; then
    echo "run-azahar.sh: Azahar failed (exit $failed, see $out/azahar.log)" >&2
  fi
fi
cleanup
trap - EXIT
if [ -n "$keys" ] && ! grep -q 'input: replaying' "$out/debug.txt" 2>/dev/null; then
  echo "run-azahar.sh: --keys: the game did not replay them; build it with tools/3ds/build-3dsx.sh --replay or EMBER_3DS_REPLAY=1" >&2
  failed=1
fi
if [ -f "$out/debug.txt" ]; then
  echo "==> $out/debug.txt ($(wc -l <"$out/debug.txt" | tr -d ' ') lines):"
  tail -n 8 "$out/debug.txt"
fi
exit "$failed"
