#!/usr/bin/env bash
# Runs the tests of the direct output to a desktop's sound server
# (src/audio/pulse.rs) on a PipeWire of their own, with silent sinks,
# apart from the one of the desktop: `scripts/test-sound-server.sh [filter]`.
# The tests call it back to have that server stopped, killed or asked.
# CARGO says which cargo to use.
set -euo pipefail

pulse_pid() { cat "$XDG_RUNTIME_DIR/pulse.pid"; }
start_pulse() {
    pipewire-pulse >"$XDG_RUNTIME_DIR/pulse.log" 2>&1 &
    echo $! >"$XDG_RUNTIME_DIR/pulse.pid"
    disown
}
ready() {
    for _ in $(seq 100); do
        timeout 1 pactl list short sinks 2>/dev/null | grep -q test_b && return
        sleep 0.1
    done
    echo "the sound server did not start" >&2
    exit 1
}
# What a sink is that passes on the sound of films as it is, as an HDMI
# output does, on an ALSA device that plays nowhere.
hdmi() {
    echo "{ factory.name = api.alsa.pcm.sink node.name = $1 node.description = \"$1\" media.class = Audio/Sink api.alsa.path = hdmi audio.channels = 2 audio.position = [ FL FR ] iec958.codecs = \"[ PCM DTS AC3 EAC3 TrueHD DTS-HD ]\" object.linger = true }"
}
ours() { pactl -f json list "$1" | jq '[.[] | select(.properties["application.name"] == "618 Player")]'; }

# Called by a test: the server of the run is the only one it may touch.
if [ "${PLAYER_TEST_SERVER_RUN:-}" ] && [ "$XDG_RUNTIME_DIR" = "$PLAYER_TEST_SERVER_RUN" ]; then
    case ${1:-} in
    stop) kill -STOP "$(pulse_pid)" ;;
    continue) kill -CONT "$(pulse_pid)" ;;
    restart) kill "$(pulse_pid)"; sleep 0.2; start_pulse; ready ;;
    clients) ours clients | jq length ;;
    hdmi) pw-cli create-node adapter "$(hdmi test_hdmi_later)" >&2 ;;
    no-hdmi) pw-cli destroy test_hdmi_later >&2 ;;
    formats) pactl list sinks | grep -c iec61937 ;;
    played-on) pactl -f json list sinks | jq -r --argjson sink "$(ours sink-inputs | jq '.[0].sink')" '.[] | select(.index == $sink).name' ;;
    streams) ours sink-inputs | jq length ;;
    name) pactl -f json list sink-inputs | jq -r '.[0].properties["application.name"]' ;;
    quieter) pactl set-sink-input-volume "$(ours sink-inputs | jq '.[0].index')" 37% ;;
    volume) ours sink-inputs | jq -r '.[0].volume | to_entries[0].value.value_percent' ;;
    *) exit 2 ;;
    esac
    exit
fi

# An older one passes over the setting that keeps this server off the real
# sound cards.
wireplumber=$(wireplumber --version | sed -n 's/.*Linked with libwireplumber //p')
if [ "$(printf '0.5\n%s\n' "${wireplumber:-0}" | sort -V | head -n1)" != 0.5 ]; then
    echo "this needs WirePlumber 0.5 or newer, not ${wireplumber:-none}" >&2
    exit 1
fi

script=$(readlink -f "$0")
run=$(mktemp -d /tmp/618sound.XXXXXX)
chmod 700 "$run"
mkdir -p "$run/config/pipewire/pipewire.conf.d" "$run/config/wireplumber/wireplumber.conf.d" "$run/state"
for sink in test_a test_b; do
    echo "{ factory = adapter args = { factory.name = support.null-audio-sink node.name = $sink node.description = \"$sink\" media.class = Audio/Sink audio.position = [ FL FR ] object.linger = true } }"
done | { echo 'context.objects = ['; cat; echo "{ factory = adapter args = $(hdmi test_hdmi) } ]"; } >"$run/config/pipewire/pipewire.conf.d/sinks.conf"
echo 'pcm.hdmi { type null }' >"$run/alsa.conf"
echo 'wireplumber.profiles = { main = { hardware.audio = disabled hardware.bluetooth = disabled hardware.video-capture = disabled } }' \
    >"$run/config/wireplumber/wireplumber.conf.d/no-hardware.conf"

# Cargo builds with the user's own folders; only the tests have these.
binary=$(${CARGO:-cargo} test --lib --no-run --message-format=json 2>/dev/null |
    jq -r 'select(.executable != null and .target.name == "player618") | .executable' | tail -n1)

cleanup() {
    [ -f "$run/pulse.pid" ] && { kill -CONT "$(cat "$run/pulse.pid")"; kill "$(cat "$run/pulse.pid")"; } 2>/dev/null || true
    kill $(jobs -p) 2>/dev/null || true
    rm -rf "$run"
}
trap cleanup EXIT
unset PULSE_SERVER PULSE_RUNTIME_PATH PIPEWIRE_REMOTE PIPEWIRE_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS DISPLAY WAYLAND_DISPLAY
export XDG_RUNTIME_DIR=$run XDG_CONFIG_HOME=$run/config XDG_STATE_HOME=$run/state
export PLAYER_TEST_SERVER=$script PLAYER_TEST_SERVER_RUN=$run
ALSA_CONFIG_PATH=$run/alsa.conf pipewire >"$run/pipewire.log" 2>&1 &
for _ in $(seq 50); do [ -S "$run/pipewire-0" ] && break; sleep 0.1; done
wireplumber >"$run/wireplumber.log" 2>&1 &
start_pulse
ready
"$binary" "audio::pulse::tests::server::${1:-}" --ignored --test-threads=1 --nocapture
