# RMixer - JACK Audio Mixer

A low-latency audio mixer application for JACK with a terminal user interface. Written in Rust.

![Screenshot](screenshot.png)

## Features

- **Configurable Ports**: Define input and output ports in YAML format
- **Real-time Level Meters**: Visual dB level indicators with green/yellow/red zones
  - Green: < -12 dB
  - Yellow: -12 dB to 0 dB
  - Red: ≥ 0 dB (clipping)
- **5-Second Peak Hold**: Visual peak indicators with decay
- **Volume Control**: -60 dB to +12 dB range with 0.5 dB steps
- **Mute & Solo**: Per-channel mute and additive solo (inputs only)
- **Mono/Stereo Support**: Channels can be mono (1 port) or stereo (2 ports)
- **Volume Persistence**: Volume levels are saved to config file on exit
- **Manual Connections**: Ports are exposed for manual connection via `jack_connect`, `qjackctl`, etc.
- **Control API**: Optional HTTP + JSON API for reading and changing volume, mute and solo
- **Headless Mode**: Runs without the TUI as a background service, controlled through the API

## Requirements

### Build Dependencies

```bash
# Debian/Ubuntu
sudo apt install build-essential libjack-jackd2-dev libclang-dev

# Fedora
sudo dnf install gcc jack-audio-connection-kit-devel clang-devel

# Arch
sudo pacman -S base-devel jack2 clang

# NixOS
# Dependencies are handled automatically via the Makefile
```

### Runtime Dependencies

- JACK server (running via `jackd`, `pipewire-jack`, or similar)

## Building

```bash
make build        # Debug build
make release      # Release build
```

Or directly with cargo (non-NixOS):

```bash
cargo build --release
```

## Usage

```bash
rmixer --config config.yaml
```

### Command Line Options

- `-c, --config <PATH>`: Path to configuration file (required)
- `--api-listen [<ADDR>]`: Enable the [control API](#control-api). Off by default
- `--api-key-file <PATH>`: Read the API key from a file. Either this or `--api-key` is required when the API is enabled
- `--api-key <KEY>`: Key that API clients must send, given on the command line
- `--headless`: Run without the TUI, controlled through the API alone. See [Headless mode](#headless-mode)
- `-v, --verbose`: Enable verbose logging
- `-h, --help`: Print help
- `-V, --version`: Print version

## Configuration

Configuration is done via a YAML file. See `config.example.yaml` for a full example.

```yaml
# JACK client name
client_name: "Mixer"

# Input channels to mix
inputs:
  - name: "Mic"           # Display name
    ports:
      - "mic_in"          # Mono: single port

  - name: "Music"
    ports:
      - "music_in_L"      # Stereo: two ports
      - "music_in_R"

# Output channels (receive sum of all inputs)
outputs:
  - name: "Main"
    ports:
      - "main_out_L"
      - "main_out_R"
```

Ports are exposed as `{client_name}:{port_name}`, e.g., `Mixer:mic_in`.

Volume levels are automatically saved to the config file on exit and restored on next startup:

```yaml
inputs:
  - name: "Mic"
    ports:
      - "mic_in"
    volume_db: -6.0       # Optional: saved volume level
```

To enable the [control API](#control-api) from the config file, add a listen address:

```yaml
api_listen: "127.0.0.1:7700"
```

The API key cannot be set in the config file: pass it with `--api-key-file` or `--api-key`.

## Controls

| Key | Action |
|-----|--------|
| `←` / `→` | Select channel |
| `↑` / `↓` | Adjust volume (±0.5 dB) |
| `0` | Reset volume to 0 dB |
| `m` | Toggle mute |
| `s` | Toggle solo (inputs only) |
| `Tab` | Switch between inputs/outputs |
| `q` / `Esc` | Quit |

## Connecting Ports

RMixer does not auto-connect ports. Use external tools to make connections:

```bash
# List available ports
jack_lsp

# Connect ports
jack_connect "Mixer:mic_in" "system:capture_1"
jack_connect "Mixer:main_out_L" "system:playback_1"
jack_connect "Mixer:main_out_R" "system:playback_2"
```

Or use graphical tools like `qjackctl`, `qpwgraph`, or `helvum`.

## Control API

External clients can read and change channel settings over HTTP while rmixer is running, with the TUI or in [headless mode](#headless-mode). Changes from the API and the keyboard act on the same state, so the TUI shows API changes on the next frame, and volumes changed through the API are saved to the config file on exit like any others.

The API runs inside the `rmixer` process and exits with it. It is off by default. Enable it with `--api-listen` or with `api_listen` in the config file; the command line takes precedence and is not written to the config file. Either way, you must also give an API key, preferably in a file that only you can read:

```bash
mkdir -p ~/.config/rmixer
touch ~/.config/rmixer/api-key
chmod 600 ~/.config/rmixer/api-key
openssl rand -hex 32 > ~/.config/rmixer/api-key

rmixer --config config.yaml --api-listen --api-key-file ~/.config/rmixer/api-key
```

`--api-key-file` keeps the key off the command line. The file must hold the key on a single line; surrounding whitespace, such as the trailing newline, is ignored. If the file can be read by its group or by others, rmixer prints a warning at startup but still uses it.

You can also give the key itself with `--api-key "$RMIXER_API_KEY"`, but see [Security](#security). The two options cannot be combined.

| Value | Listens on |
|-------|------------|
| `--api-listen` with no value | `127.0.0.1:7700` |
| `PORT`, e.g. `8000` | `127.0.0.1:PORT` |
| `IP:PORT`, e.g. `[::1]:8000` | That address |

Host names are not accepted. With the API enabled, names must be unique within the inputs and within the outputs, because channels are addressed by name; rmixer refuses to start otherwise. rmixer also refuses to start if the address cannot be bound, if the API is enabled without a key or with an empty one, if `--api-key` or `--api-key-file` is given without the API being enabled, or if the key file cannot be read, is empty, is not valid UTF-8 or holds more than one line. Errors about the key file name the file but never show its content.

### Security

**An API key is required.** Every request must carry the key the instance was started with, in the header `Authorization: Bearer <key>`, including read-only requests and requests from loopback. There is no query parameter form. Use a long random value of printable ASCII characters, such as the output of `openssl rand -hex 32`: anyone with the key can change the mixer, including raising a channel to +12 dB.

**Traffic is not encrypted.** The API speaks plain HTTP, so the key and all requests can be read by anything that can see the traffic. The API listens on loopback unless you choose otherwise. Binding any other address, such as `0.0.0.0:7700`, sends the key over the network in the clear, and rmixer prints a warning at startup when you do. On untrusted networks, put a TLS proxy or VPN in front of the API.

**A key on the command line is not private.** Other local users can see it in the process list, for example with `ps`, and it may land in your shell history or in the script that starts rmixer. Use `--api-key-file` instead, with the file readable only by you (`chmod 600`). On a shared machine where you must use `--api-key`, assume that local users can learn the key.

The key is never written to the config file or to logs.

### Endpoints

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/api/v1/state` | All channels: name, port count, volume, mute, solo |
| `PATCH` | `/api/v1/inputs/{name}` | Update any of `volume_db`, `volume_delta_db`, `muted`, `soloed` |
| `PATCH` | `/api/v1/outputs/{name}` | Update any of `volume_db`, `volume_delta_db`, `muted` |

Names are case-sensitive and must be percent-encoded in the path where needed, e.g. `Lead%20Vocal`.

```bash
$ curl http://127.0.0.1:7700/api/v1/state \
    -H "Authorization: Bearer $RMIXER_API_KEY"
{"inputs":[{"name":"Mic","port_count":1,"volume_db":-6.0,"muted":false,"soloed":false}],
 "outputs":[{"name":"Main","port_count":2,"volume_db":0.0,"muted":false}]}

$ curl -X PATCH http://127.0.0.1:7700/api/v1/inputs/Mic \
    -H "Authorization: Bearer $RMIXER_API_KEY" \
    -H 'Content-Type: application/json' \
    -d '{"volume_db": -6.0}'
{"name":"Mic","port_count":1,"volume_db":-6.0,"muted":false,"soloed":false}
```

(Output of the first command is wrapped here for readability.)

Fields of a `PATCH` request:

| Field | Type | Meaning |
|-------|------|---------|
| `volume_db` | number | Set the volume. Clamped to -60 to +12 dB |
| `volume_delta_db` | number | Change the volume relative to its current value, e.g. from a rotary encoder. The result is clamped to the same range |
| `muted` | boolean | Set mute |
| `soloed` | boolean | Set solo. Inputs only |

At least one field is required, and `volume_db` and `volume_delta_db` cannot be combined. A request is applied as a whole or not at all. The response is the channel state actually applied, so it shows the clamped volume. Outputs have no `soloed` field.

Errors have a JSON body of the form `{"error": "..."}`:

| Status | Meaning |
|--------|---------|
| `400` | Invalid request, including `soloed` on an output and unknown fields. Nothing was changed |
| `401` | Missing or wrong API key. Sent with `WWW-Authenticate: Bearer`, before the request body is read. Nothing was changed |
| `404` | Unknown channel or path |
| `405` | Wrong method for this path |
| `413` | Request body too large |
| `503` | The control queue is full, rmixer is shutting down, or the JACK server has shut the audio engine down. Nothing was changed; a full queue is usually temporary, so the request can be retried |

Meter data is not available through the API, and mute and solo are not persisted.

## Headless Mode

With `--headless`, rmixer runs without the TUI: it does not touch the terminal, needs none, and does not read standard input. It is controlled through the [control API](#control-api) alone, which behaves exactly as with the TUI, so the API must be enabled: rmixer refuses to start with `--headless` and no API listen address.

```bash
rmixer --config config.yaml --headless --api-listen --api-key-file ~/.config/rmixer/api-key
```

rmixer then runs until it is stopped:

- **SIGINT or SIGTERM**: rmixer stops accepting changes, saves the volumes to the config file and exits with status 0. Further signals during this shutdown are ignored, so the save always completes.
- **JACK shuts the client down**, for example because the JACK server stopped: rmixer logs the reason, saves the volumes and exits with status 1, so that a service manager can restart it. From that moment the API answers changes with `503`, as they would no longer reach the audio.

The TUI does not exit when JACK shuts the client down: once its title bar shows `AUDIO ENGINE STOPPED`, key presses no longer change the mixer, and the volumes are saved when you quit.

As with the TUI, volumes are saved only on these exits, not while running, so changes since startup are lost if rmixer is killed with SIGKILL or crashes. Warnings and errors go to standard error; `--verbose` adds more detail.

A systemd user unit could look like this. Adjust the path in `ExecStart` to where the `rmixer` binary is installed. `After=pipewire.service` applies when PipeWire runs as a systemd user service, which most distributions do; with another JACK server, order the unit after that server instead.

```ini
[Unit]
Description=RMixer audio mixer
After=pipewire.service

[Service]
ExecStart=%h/.cargo/bin/rmixer --config %h/.config/rmixer/config.yaml --headless --api-listen --api-key-file %h/.config/rmixer/api-key
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
```

`systemctl --user stop` sends SIGTERM, so the volumes are saved.

## Architecture

```
┌─────────────────────┐     meters (rtrb)     ┌─────────────────────┐
│    Audio Thread     │──────────────────────►│     UI Thread       │
│                     │                       │                     │
│  JACK Process       │                       │  ratatui + crossterm│
│  Callback           │                       │  Event handling     │
│  Level metering     │                       │  Rendering          │
│                     │                       └──────────┬──────────┘
│                     │                                  │ mutex
│                     │    control (rtrb)     ┌──────────▼──────────┐
│                     │◄──────────────────────│     Mixer Core      │
│                     │                       │  Volume, mute, solo │
└─────────────────────┘                       └──────────▲──────────┘
                                                         │ mutex
                                              ┌──────────┴──────────┐
                                              │     API Thread      │
                                              │  Optional, HTTP     │
                                              └─────────────────────┘
```

- **Mixer core**: The single source of truth for volume, mute and solo. The TUI and the API act on it through the same operations, and it alone sends control messages. The audio thread never touches it or its lock
- **One shutdown sequence**: The TUI and headless mode stop the same way: close the core, so that later requests are refused rather than lost, save the volumes, then stop the audio engine. In headless mode there is no UI thread, and meter data goes unread
- **Absolute control messages**: Messages carry the value to set, and are queued in the same order as the changes to the core, so the audio thread stays in step with it. If a change does not fit in the queue, the core is left as it was
- **Lock-free communication** via `rtrb` ring buffers
- **Real-time safe** audio processing (no allocations in audio callback)
- **Synchronized I/O**: Single JACK process callback handles all inputs and outputs
- **60 FPS** UI refresh rate

## License

MIT
