#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

usage() {
  cat <<'USAGE'
tools/3ds/run-azahar.sh [--seconds N] [--shots "T1 T2 ..."] [--keys "T:BUTTON ..."] [--taps "T:X,Y ..."]
                        [--out dir] [--new-3ds] [--console-speed] [--cpu-clock N] [--keep-user] [--azahar path]
                        Game.3dsx|Game.cia

Boots the game in Azahar (macOS), as an Old 3DS unless --new-3ds, and runs it for N seconds
(default 10) after its first frame. Saves both screens at native size at each shot time (whole
seconds after the first frame, default N/2 and N-1):
  <out>/<T>s-top.png (400x240), <out>/<T>s-bottom.png (320x240); <T>s-window.png when a shot fails
  <out>/debug.txt    the game's svcOutputDebugString lines (the engine log)
  <out>/azahar.log   Azahar's whole log
--keys       presses buttons, each "T:BUTTON[+BUTTON...][/HOLD]": T seconds into the game, held HOLD seconds
             (default 0.15), both counted in frames at 60 a second, so a slow frame delays later presses.
             The game must be built with replay (build-3dsx.sh --replay, or EMBER_3DS_REPLAY=1 for ember package).
             Buttons: a b x y l r zl zr start select, up down left right (the D-pad), cup cdown cleft cright
             (the Circle Pad). E.g. "8:start 10:a 12:cdown/1.5". The engine reads them from the SD card,
             so presses need no window focus; debug.txt logs each as it starts
--taps       touches the bottom screen, each "T:X,Y[/HOLD]": pixel X,Y of the 320x240 screen T seconds after
             the first frame, held HOLD seconds (default 0.15). Unlike --keys these count wall-clock time.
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
--azahar     Azahar's app or binary (default $AZAHAR, else /Applications/Azahar.app)

Package the game first: ember package --target 3ds (EMBER_3DS_CIA=1 adds the .cia, EMBER_3DS_REPLAY=1 lets --keys
work), or tools/3ds/build-3dsx.sh.
Azahar runs from a fresh user directory with a copy of your Azahar config, so your own settings and
saves stay untouched. A .cia is installed into that directory first. Needs the Screen Recording
permission for the terminal (screencapture) and swiftc (Xcode Command Line Tools).
USAGE
  exit "${1:-0}"
}

seconds=10
shots=""
keys=""
taps=""
out=""
new3ds=false
console_speed=false
cpu_clock=""
keep_user=0
azahar="${AZAHAR:-/Applications/Azahar.app}"
game=""
while [ $# -gt 0 ]; do
  case "$1" in
    --seconds) seconds="${2:?--seconds needs a number}"; shift 2 ;;
    --shots) shots="${2:?--shots needs a list}"; shift 2 ;;
    --keys) keys="${2:?--keys needs a list}"; shift 2 ;;
    --taps) taps="${2:?--taps needs a list}"; shift 2 ;;
    --out) out="${2:?--out needs a directory}"; shift 2 ;;
    --new-3ds) new3ds=true; shift ;;
    --console-speed) console_speed=true; shift ;;
    --cpu-clock) cpu_clock="${2:?--cpu-clock needs a percentage}"; shift 2 ;;
    --keep-user) keep_user=1; shift ;;
    --azahar) azahar="${2:?--azahar needs a path}"; shift 2 ;;
    -h|--help) usage 0 ;;
    -*) echo "run-azahar.sh: unknown argument '$1'" >&2; usage 2 ;;
    *) game="$(realpath "$1")"; shift ;;
  esac
done

die() { echo "run-azahar.sh: $*" >&2; exit 1; }

[ -n "$game" ] || die "give a .3dsx or .cia"
[ -f "$game" ] || die "no $game"
case "$game" in *.3dsx | *.cia) ;; *) die "$game is not a .3dsx or .cia" ;; esac
azahar="${azahar%/}"
[[ "$azahar" == */Contents/MacOS/azahar ]] && azahar="${azahar%/Contents/MacOS/azahar}"
bin="$azahar/Contents/MacOS/azahar"
[ -x "$bin" ] || die "no Azahar app at $azahar (set AZAHAR or --azahar)"
[[ "$seconds" =~ ^[0-9]+$ ]] && [ "$seconds" -ge 2 ] || die "--seconds must be a whole number, at least 2"
[ -n "$shots" ] || shots="$((seconds / 2)) $((seconds - 1))"
for t in $shots; do [[ "$t" =~ ^[0-9]+$ ]] || die "--shots takes whole seconds, not '$t'"; done
if [ -n "$cpu_clock" ]; then
  [[ "$cpu_clock" =~ ^[0-9]+$ ]] && [ "$cpu_clock" -ge 5 ] && [ "$cpu_clock" -le 400 ] || die "--cpu-clock takes 5 to 400"
elif [ "$console_speed" = true ]; then
  cpu_clock=40; [ "$new3ds" = true ] && cpu_clock=120
fi
name="$(basename "${game%.*}")"
[ -n "$out" ] || out="$root/out/3ds/azahar/$name"
mkdir -p "$out"
out="$(realpath "$out")"

cache="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/azahar-capture"
source_hash="$(shasum "$root/tools/3ds/azahar-capture.swift" | cut -c1-12)"
capture="$cache/azahar-capture-$source_hash"
if [ ! -x "$capture" ]; then
  mkdir -p "$cache"
  rm -f "$cache"/azahar-capture-*
  swiftc -O -o "$capture" "$root/tools/3ds/azahar-capture.swift" || die "could not build azahar-capture"
fi

run="$(mktemp -d "${TMPDIR:-/tmp}/run-azahar.XXXXXX")"
pid=""
touch_pid=""
cleanup() {
  [ -z "$touch_pid" ] || kill "$touch_pid" 2>/dev/null || true
  touch_pid=""
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    for _ in 1 2 3 4 5 6; do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
    kill -9 "$pid" 2>/dev/null || true
  fi
  pid=""
  # Azahar's log file is only flushed on errors, so the log comes from its console output.
  if [ -f "$run/console.log" ]; then
    perl -pe 's/\e\[[0-9;]*m//g' "$run/console.log" >"$out/azahar.log"
    perl -ne 'print "$1\n" if /Debug\.Emulated <Debug> \S+:\d+: (.*?)\s*$/' "$out/azahar.log" >"$out/debug.txt"
  fi
  if [ "$keep_user" = 1 ] && [ -d "$run/data" ]; then rm -rf "$out/user"; mkdir -p "$out/user"; mv "$run/data" "$run/config" "$out/user/"; fi
  rm -rf "$run"
}
trap cleanup EXIT

# Azahar on macOS uses the XDG directories instead of ~/Library/Application Support/Azahar when one
# of them exists (it changes into its bundle at start, so ./user does not work).
xdg=("XDG_DATA_HOME=$run/data" "XDG_CONFIG_HOME=$run/config" "XDG_CACHE_HOME=$run/cache")
mkdir -p "$run/data/azahar-emu/sdmc/3ds" "$run/config/azahar-emu" "$run/cache/azahar-emu"
# libctru's NDSP loads the DSP firmware from here; Azahar's HLE DSP ignores its content.
printf 'ember run-azahar placeholder\n' >"$run/data/azahar-emu/sdmc/3ds/dspfirm.cdc"
if [ -n "$keys" ]; then
  # ember-3ds replays these (targets/3ds/src/input.rs, Replay): FRAME BUTTON[+BUTTON...] FRAMES.
  python3 - "$keys" >"$run/data/azahar-emu/sdmc/3ds/ember-input.txt" <<'PY' || exit 1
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
  python3 "$root/tools/3ds/azahar-touch.py" --port-file "$run/touch-port" --start-file "$run/first-frame" \
    --log "$out/taps.txt" "$taps" &
  touch_pid=$!
  for _ in $(seq 50); do [ -f "$run/touch-port" ] || { kill -0 "$touch_pid" 2>/dev/null || break; sleep 0.1; }; done
  [ -f "$run/touch-port" ] || die "the touch server did not start"
  touch_port="$(cat "$run/touch-port")"
fi
base_config="$HOME/Library/Application Support/Azahar/config/qt-config.ini"
[ -f "$base_config" ] || base_config=/dev/null
python3 - "$base_config" "$run/config/azahar-emu/qt-config.ini" "$new3ds" "$touch_port" "$cpu_clock" "$console_speed" <<'PY'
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
for line in open(base, encoding="utf-8").read().splitlines():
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
with open(dest, "w", encoding="utf-8") as f:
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
# Azahar stops at a warning when its parent is not launchd, so it runs detached. Through `open` it would
# need its own permission for the folders it reads.
(env "${xdg[@]}" "$bin" "$boot" </dev/null >/dev/null 2>"$run/console.log" & echo $! >"$run/pid")
pid="$(cat "$run/pid")"
start=$SECONDS
mode=Old; [ "$new3ds" = true ] && mode=New
speed=""; [ -n "$cpu_clock" ] && speed=", CPU clock $cpu_clock %"; [ "$console_speed" = true ] && speed="$speed, 3DS GPU timings"
echo "==> Azahar ($mode 3DS$speed) pid $pid: $game for ${seconds}s"

until "$capture" "$pid" "$run" 2>/dev/null; do
  kill -0 "$pid" 2>/dev/null || die "Azahar exited before the first frame (see $out/azahar.log)"
  [ $((SECONDS - start)) -lt 60 ] || die "no frame in 60 s (see $out/azahar.log)"
  sleep 0.3
done
echo "==> first frame after $((SECONDS - start)) s"
start=$SECONDS
: >"$run/first-frame"

failed=0
for t in $(printf '%s\n' $shots | sort -n); do
  while [ $((SECONDS - start)) -lt "$t" ]; do sleep 0.2; done
  kill -0 "$pid" 2>/dev/null || { echo "run-azahar.sh: Azahar exited after $((SECONDS - start)) s" >&2; failed=1; break; }
  rm -f "$run"/window-*.png
  if "$capture" "$pid" "$run" "$out/${t}s"; then
    echo "==> $out/${t}s-top.png, ${t}s-bottom.png"
  else
    cp "$run"/window-*.png "$out/${t}s-window.png" 2>/dev/null || true
    failed=1
  fi
done
while [ $((SECONDS - start)) -lt "$seconds" ] && kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
cleanup
trap - EXIT
echo "==> $out/debug.txt ($(wc -l <"$out/debug.txt" | tr -d ' ') lines):"
tail -n 8 "$out/debug.txt"
exit "$failed"
