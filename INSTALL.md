# Installing Rambler

Rambler runs on 64-bit Linux, macOS, and Windows with the same features.

## Requirements

- A 64-bit CPU and operating system. Intel and AMD CPUs need AVX2 and FMA (2013
  or newer)
- A working microphone
- Rust 1.99 or newer and Cargo
- A desktop session with Vulkan or OpenGL on Linux, Metal on macOS, or
  Direct3D 11 on Windows (which also works without a GPU)
- About 3 GB for the models (a 2.4 GB download), plus space for the Rust build
- Enough memory to load the ASR and cleaner models; 8 GB of available RAM is a
  practical minimum for the current model pair

Rambler runs inference locally on the CPU. It does not require CUDA, ROCm,
Python, Node.js, a server, or API keys.

The following files must exist before transcription can run. On first start,
click **Set up Rambler** on the indicator to install them:

```text
assets/models/qwen3-asr-0.6b/model.safetensors
assets/models/s1-mini-q4_k_m.gguf
assets/models/s1-mini-tokenizer.json
```

Keep the entire `assets/models/qwen3-asr-0.6b/` directory; the tokenizer,
configuration files in it are also required. Model selection is
described in the [developer guide](docs/DEVELOPMENT.md#selecting-an-asr-model).

## Install Rust

Use [rustup](https://rustup.rs/) so that Cargo and the stable Rust compiler are
installed together.

Linux or macOS:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable
```

On Windows, download and run `rustup-init.exe` from the same website. Select
the default MSVC toolchain. Open a new terminal after installation, then check:

```text
rustc --version
cargo --version
```

## Ubuntu and Debian

Install the compiler, Incular native desktop dependencies, ALSA headers, and
OpenBLAS:

```bash
pkexec apt-get update
pkexec apt-get install build-essential curl pkg-config lld \
  libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libvulkan-dev \
  libasound2-dev libopenblas-dev
```

Install the one-time keyboard access rule used by the global Ctrl gestures and
for pasting:

```bash
pkexec install -m 0644 packaging/72-rambler-keyboard.rules \
  /etc/udev/rules.d/72-rambler-keyboard.rules
pkexec udevadm control --reload-rules
pkexec udevadm trigger --subsystem-match=input --subsystem-match=misc
```

If Ctrl gestures are unavailable immediately afterward, log out and back in or
reboot once. Without the rule, record with the microphone button; the text is
copied and you paste it yourself.

Build and run from the repository root:

```bash
cargo run --release
```

No environment variables, `sudo`, `pkexec`, wrapper scripts, or resource-limit
changes are needed when running the app.

## Fedora

```bash
pkexec dnf install curl libxkbcommon-devel wayland-devel vulkan-loader-devel \
  alsa-lib-devel openblas-devel pkgconf-pkg-config
pkexec dnf group install c-development
```

Then install the keyboard rule using the three `pkexec` commands in the
[Ubuntu and Debian section](#ubuntu-and-debian), and run:

```bash
cargo run --release
```

## Arch Linux and Manjaro

```bash
pkexec pacman -Syu
pkexec pacman -S --needed base-devel curl libxkbcommon wayland vulkan-icd-loader \
  alsa-lib openblas pkgconf
```

Then install the keyboard rule using the three `pkexec` commands in the
[Ubuntu and Debian section](#ubuntu-and-debian), and run:

```bash
cargo run --release
```

For another Linux distribution, install the equivalents of libxkbcommon,
Wayland development headers, a Vulkan/OpenGL driver, ALSA development headers,
OpenBLAS, a C/C++ build toolchain, and `pkg-config`.

## macOS

Install Apple's command-line developer tools:

```bash
xcode-select --install
```

Install Rust as described above, then run from the repository root:

```bash
cargo run --release
```

The optimized Qwen path uses Apple's built-in Accelerate framework, so a
separate OpenBLAS installation is not needed. macOS will ask for microphone
access the first time Rambler records; allow it under **System Settings →
Privacy & Security → Microphone** if it was previously denied.

The Ctrl gesture only reads whether Ctrl is held. If it does not respond, allow
Rambler (or the terminal that started it) under **System Settings → Privacy &
Security → Input Monitoring**. The microphone button always works.

Pasting needs permission to press Cmd+V. Allow Rambler (or the terminal that
started it) under **System Settings → Privacy & Security → Accessibility**.
Until then, the text is copied and you paste it yourself.

## Windows 10 and 11

Install:

1. Visual Studio 2022 Build Tools with **Desktop development with C++** and a
   Windows SDK.
2. Rust using `rustup-init.exe` and the stable MSVC toolchain.

Then run from the repository root:

```powershell
cargo run --release
```

Allow microphone access when Windows asks. If it was denied, enable it under
**Settings → Privacy & security → Microphone**.

The Ctrl gesture needs no setup. Windows hides key presses from Rambler while a
program running as administrator is in front, and Rambler cannot paste into it.
Use the microphone button there and paste the text yourself.

## Verify the installation

On Linux with a systemd user session, run checks inside the memory-limited
runner. It caps the entire command at 8 GiB RAM with no swap and a 20-minute
timeout, uses two build jobs, and runs tests serially:

```bash
scripts/test-constrained.sh
scripts/test-constrained.sh cargo clippy --all-targets --locked -- -D warnings
cargo run --release
```

On macOS and Windows, run Cargo directly:

```powershell
cargo test --workspace --locked
cargo clippy --all-targets --locked -- -D warnings
cargo run --release
```

Successful startup shows a small dark indicator at the bottom of the screen.
Click into any text field, tap Ctrl, then hold it while you speak. When you let
go, the text appears at your cursor.

## Start with your computer

Turn on **Settings → Start with your computer**. Rambler then starts when you sign in,
from where it is now, so turn the switch on again if you move it. It adds one
entry for your user account and removes it when you turn the switch off:

- Windows: `Rambler` under `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`
- macOS: `~/Library/LaunchAgents/io.github.ferrb9579.rambler.plist`
- Linux: `~/.config/autostart/rambler.desktop`

Only one copy of Rambler runs at a time. Starting it again does nothing.

## Troubleshooting

### The desktop window cannot start

Run from a graphical desktop session and check that a compatible Vulkan or
OpenGL driver is installed on Linux.

### A test exceeds memory or hangs

Use `scripts/test-constrained.sh` on Linux. Adjust
`RAMBLER_TEST_MEMORY_HIGH`, `RAMBLER_TEST_MEMORY_MAX`, and
`RAMBLER_TEST_TIMEOUT` only when the machine has enough available memory.
See the [audio and memory checks](docs/DEVELOPMENT.md#end-to-end-audio-check) for model
tests that reuse one worker and report memory after each request.

### Linux reports that the Ctrl shortcut is unavailable

Check that the rule is installed:

```bash
test -f /etc/udev/rules.d/72-rambler-keyboard.rules && echo installed
```

Reload the rule using the commands above, then log out and back in. Do not run
Rambler itself as root.

### OpenBLAS cannot be found

Install the OpenBLAS development package for the distribution, then rebuild:

```bash
cargo clean -p qwen-asr
cargo run --release
```

### Microphone recording fails

Check the operating system's microphone privacy settings and confirm that an
input device is selected. On Linux, verify that the desktop's sound settings
can record from the same device before debugging Rambler.

### Model assets are missing

Run this from the repository root:

```bash
test -f assets/models/qwen3-asr-0.6b/model.safetensors
test -f assets/models/s1-mini-q4_k_m.gguf
test -f assets/models/s1-mini-tokenizer.json
```

Click **Set up Rambler** on the indicator, or **Settings → Download missing**,
then record again. Downloads run only when explicitly requested, and continue
where they stopped after an interruption.

## Upstream platform references

- [Incular installation](https://github.com/FabortLabs/incular/blob/master/docs/content/docs/introduction/installation.mdx)
- [Rust and Cargo installation](https://doc.rust-lang.org/stable/cargo/getting-started/installation.html)
- [Apple microphone authorization](https://developer.apple.com/documentation/bundleresources/requesting-authorization-for-media-capture-on-macos)
