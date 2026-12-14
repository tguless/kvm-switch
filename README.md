# kvm-switch

This is [tguless's enhanced fork](https://github.com/tguless/kvm-switch) of
[jensenbox/kvm-switch](https://github.com/jensenbox/kvm-switch). It adds selection
by enumeration index or backend ID, switching all matching displays, a dry run,
and setup that works when macOS reports duplicate IDs and `model=?`.

## Two identical monitors on a Mac

```sh
kvm-switch list
# [0] backend=MacOS id="Gigabyte M32U" mfg=? model=?
# [1] backend=MacOS id="Gigabyte M32U" mfg=? model=?

# Select just one monitor; indices start at zero.
kvm-switch --display 0 --dry-run set 0x0f
kvm-switch --display 0 set 0x0f

# Or send the same input command to both monitors.
kvm-switch --all --dry-run set 0x0f
kvm-switch --all set 0x0f
```

`0x0f` is DisplayPort in the M32U example below. Use the input appropriate to
each physical connection; `--all` sends the **same value** to every match.
For different ports, run one `--display INDEX set VALUE` command per monitor.
Index order can change after reconnecting, waking or restarting: check `list`
before reusing an index. Identical backend IDs cannot uniquely select a monitor.
Unknown model fields are not replaced with the ID or the text `"(unknown)"`.

`--id "EXACT ID"` and `--model-name "EXACT MODEL"` can filter targets, optionally
combined with `--all`. `--display` refers to the original index in `list`, even
when combined with a filter. Ambiguous selection fails before any switch command
is sent. Each explicitly supplied CLI selection replaces saved selection, so
`--display` or `--all` can bypass an older broken setup file. `get` and `set`
also work without a config. Invalid saved configs produce an error rather than
silently selecting a different display.

Persist a single index in your normal config:

```toml
target_input = 0x0f
[monitor]
index = 0
```

Or replace `index = 0` with `all = true` to switch all displays. A unique backend
ID can instead be saved as `id = "..."`. Existing `model_name` configs remain
supported. `setup` saves a unique ID if available, otherwise the selected index;
it no longer writes a non-matching placeholder for an unknown model.

`--all` snapshots the selected handles, attempts every target, and returns a
nonzero status if any operation fails. Switching can disconnect the control
path; success means the command was sent, not that video, USB or audio has been
confirmed. Check all three after testing. This tool does not wake the destination
computer or change screen timeouts, and may encounter the same no-signal fallback
as the physical button. Keep the monitor's physical input control available.

## Install this fork on an Apple Silicon Mac

Download the installer from this fork, then install separately from Homebrew:

```sh
curl -fsSL https://raw.githubusercontent.com/tguless/kvm-switch/main/install.sh -o /tmp/kvm-switch-install.sh
KVM_PREFIX="$HOME/.local" sh /tmp/kvm-switch-install.sh
"$HOME/.local/bin/kvm-switch" --version
"$HOME/.local/bin/kvm-switch" --all --dry-run set 0x0f
```

Use the full path above while testing so the upstream Homebrew binary is not
selected by mistake. Add `$HOME/.local/bin` before `/opt/homebrew/bin` in `PATH`
if you want this fork to be the default. Release archives are checksummed, not
Developer ID signed or notarized. To build from source with Rust installed:

```sh
cargo install --git https://github.com/tguless/kvm-switch --tag v0.3.0 --locked
```

The original project's Homebrew tap installs upstream, not this fork. Self-update
in this fork uses `tguless/kvm-switch` releases.

## Original project overview

Tiny cross-platform CLI that flips a monitor's active input via **DDC/CI**.

Built for monitors with a built-in **KVM switch** — where switching the video input also switches the monitor's USB hub. Bind the same hotkey on each computer and you have a one-keystroke KVM with no extra hardware.

Confirmed working on a **Gigabyte M32U** between Linux (DisplayPort) and a Mac (USB-C / DP-alt-mode). Should work on any DDC/CI-capable monitor — the values you put in the config will be monitor-specific.

## How it works

DDC/CI exposes a small set of "VCP" controls on most modern monitors. Feature `0x60` is **Input Source** — writing a value to it tells the monitor to switch inputs. On monitors with a built-in KVM, the USB hub follows.

`kvm-switch` is a thin wrapper around the [`ddc-hi`](https://crates.io/crates/ddc-hi) crate that:

1. Reads a per-host config file (`~/.config/kvm-switch/config.toml` on Linux, `~/Library/Application Support/kvm-switch/config.toml` on macOS).
2. Writes `target_input` to VCP `0x60` on the matching display.

Because the binary just sends "set input source = X", each host's config holds the value of **the other** host's input. Hit the hotkey here → the monitor flips to the other machine, and the hotkey on *that* machine flips it back.

## Usage

```sh
kvm-switch                # = `switch` — set VCP 0x60 to config's target_input
kvm-switch switch         # same thing
kvm-switch setup          # interactive first-run config writer
kvm-switch list           # list detected displays
kvm-switch get            # read current VCP 0x60
kvm-switch set 0x10       # write a value directly (hex)
kvm-switch update         # self-update from the latest GitHub release
kvm-switch update --check # check for a newer version without installing
```

`kvm-switch update` downloads this fork's latest release tarball for your OS+arch
and swaps the running binary in place. Keep this fork separate from the upstream
Homebrew installation as shown above; upgrading the upstream tap does not install
these enhancements.

## Hotkey binding

Pick one hotkey for both machines (e.g. `Ctrl+Alt+K`) and bind it on each OS.

### Linux

| Environment | Where |
|-------------|-------|
| GNOME | Settings → Keyboard → Keyboard Shortcuts → Custom |
| KDE Plasma | System Settings → Shortcuts → Custom Shortcuts |
| sway / i3 | `bindsym Ctrl+Mod1+k exec kvm-switch` in config |
| Hyprland | `bind = CTRL ALT, K, exec, kvm-switch` |

### macOS

Built-in shortcuts can't run arbitrary binaries; use one of:

- **Hammerspoon** (`~/.hammerspoon/init.lua`):

  ```lua
  hs.hotkey.bind({"ctrl", "alt"}, "K", function()
    hs.execute(os.getenv("HOME") .. "/.local/bin/kvm-switch", true)
  end)
  ```

- **Karabiner-Elements** with a `complex_modifications` rule that runs `kvm-switch` on `ctrl+option+k`.

- **Raycast / Alfred** with a script command.

## Caveats

- Switching the video also switches the KVM's USB-B port. The moment you flip away, the source machine loses keyboard/mouse — there's no "switch back from the machine that just lost focus" unless you bind a hotkey on the other side too.
- DDC/CI write throughput is glacial (~50–200 ms) and some firmware briefly locks out further writes for ~1 s after a successful set. The binary doesn't retry — it just writes once.
- VCP `0x60` semantics vary across monitor firmware. The advertised capabilities can be incomplete (e.g. M32U firmware advertises only VGA/DVI/DP-1/HDMI-1 even though DP-2/HDMI-2/USB-C all work). Probe with `kvm-switch set 0xNN` to find your values.
- No retries, no daemon, no IPC. One binary, one config, one hotkey per host.

## License

MIT — see [LICENSE](LICENSE).
