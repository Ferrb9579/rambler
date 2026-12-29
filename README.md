<h1 align="center">Rambler</h1>

<p align="center">
  <strong>Talk instead of typing, in any app. Your voice never leaves your computer.</strong>
</p>

<p align="center">
  <img alt="Windows, macOS, Linux" src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-315fdb">
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-315fdb">
</p>

<p align="center">
  <a href="#get-started">Get started</a> ·
  <a href="#how-to-use-it">How to use it</a> ·
  <a href="#settings">Settings</a> ·
  <a href="#questions">Questions</a> ·
  <a href="docs/DEVELOPMENT.md">For developers</a>
</p>

<p align="center">
  <img src="docs/images/demo.gif" width="800" alt="Tap Ctrl, hold it and speak, then let go: the sentence appears in the message being written.">
</p>

<p align="center"><sub>An illustration made with real captures of the indicator. The wait is shortened; see <a href="#how-fast-is-it">how fast it is</a>.</sub></p>

Rambler is a tiny voice typing app. Tap Ctrl, hold it, and speak. When you let go,
your words appear where your cursor is, with punctuation, capitals, and grammar
already cleaned up.

## Why Rambler

- **Private.** Speech recognition and cleanup run on your own computer. There is no
  account, no API key, and no server that hears you.
- **Works in the app you are in.** Mail, chat, documents, code: Rambler pastes at your
  cursor and then puts your clipboard back the way it was.
- **Stays out of the way.** A small indicator at the bottom of the screen is the whole
  app. With the shortcut, you never leave what you are writing.
- **Knows your words.** Add names and technical terms, and Rambler spells them your way.
- **Works offline.** After one model download, you don't need an internet connection.
- **No graphics card needed.** It runs on an ordinary processor.

## Get started

You need a microphone, about 3 GB of disk space, 8 GB of free memory, and
[Rust](https://rustup.rs/) to build it. [INSTALL.md](INSTALL.md) lists what your system
needs first.

```bash
git clone https://github.com/Ferrb9579/rambler.git
cd rambler
cargo run --release
```

On the first start, click **Set up Rambler** on the indicator. It downloads the speech
models once (2.4 GB). If the download is interrupted, it continues where it stopped.

<details>
<summary><strong>One more step on macOS and Linux</strong></summary>

<br>

**macOS** asks for the microphone the first time you record. To let Rambler paste for
you, also allow it under **System Settings → Privacy & Security → Accessibility**.

**Linux** needs a rule that lets Rambler notice Ctrl and paste. Install it once:

```bash
pkexec install -m 0644 packaging/72-rambler-keyboard.rules /etc/udev/rules.d/72-rambler-keyboard.rules
pkexec udevadm control --reload-rules
pkexec udevadm trigger --subsystem-match=input --subsystem-match=misc
```

Without these permissions Rambler still works: use the microphone button, then paste
the text yourself.

</details>

## How to use it

1. Click where you want the text.
2. **Tap Ctrl, then press it again and hold.** Speak while the bars move.
3. **Let go.** Your text appears at the cursor.

| To do this | Do this |
| --- | --- |
| Dictate | Tap <kbd>Ctrl</kbd>, then hold it and speak |
| Throw a recording away | Press <kbd>Esc</kbd> |
| Record without holding a key | Point at the indicator and click the microphone |
| Copy the last text again | Point at the indicator and click the copy button |
| Open Settings | Point at the indicator and click the gear |
| Move the indicator | Drag it |

Shortcuts such as Ctrl+C keep working as usual. The indicator returns to the bottom
center when Rambler restarts.

<p align="center">
  <img src="docs/images/states.png" width="880" alt="The indicator at rest, listening, writing, showing its three buttons, recording hands-free, and saying that the text was copied.">
</p>

## Settings

<p align="center">
  <img src="docs/images/settings.png" width="880" alt="The Settings page in the light and dark themes.">
</p>

- **Ctrl shortcut:** turn the shortcut off and use only the microphone button.
- **Paste automatically:** turn it off to only copy the text.
- **Vocabulary:** one name or term per line. It applies to your next recording.
- **Theme:** light, dark, or the same as your system.
- **Always on top:** keep the indicator above other windows.
- **Start with your computer:** be ready as soon as you sign in. This is off until you
  turn it on.
- **Speech models:** check the models, or download what is missing.

## Questions

### Is it really private?

Yes. The only thing Rambler uses the internet for is downloading the speech models from
Hugging Face, when you ask it to. Your recordings and text are not sent anywhere.

### How fast is it?

An 11-second recording took about 4 seconds to become clean text on a Ryzen 9 8940HX
laptop with Windows. A faster or slower processor changes that. The models load in the
background while you speak for the first time.
[More measurements](docs/DEVELOPMENT.md#cpu-performance)

### Which languages does it understand?

English, for now.

### How long can I speak?

A few minutes at a time. The cleanup step takes roughly 600 words at once and refuses
anything longer, so split long dictations.

### The shortcut does nothing in one of my windows

On Windows, a program running as administrator hides key presses from Rambler and can't
be pasted into. Use the microphone button there and paste the text yourself.

### The indicator is in the wrong place on Linux

On Wayland, the desktop decides where windows appear. Drag the indicator where you want
it.

### Where are my settings and models?

In the `assets` folder when you run Rambler from its project folder. Otherwise in
`%LOCALAPPDATA%\Rambler` on Windows, `~/Library/Application Support/Rambler` on macOS,
and `~/.local/share/rambler` on Linux.

More help is in [INSTALL.md](INSTALL.md#troubleshooting).

## For developers

Rambler is written in Rust with the [Incular](https://github.com/FabortLabs/incular)
interface library. Speech recognition uses Qwen3-ASR 0.6B, and cleanup uses S1-mini by
Superwhisper. [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) explains the design, the
measurements, and the tests.

```bash
cargo test --workspace --locked
cargo clippy --all-targets --locked -- -D warnings
```

Found a bug or have an idea? [Open an issue](https://github.com/Ferrb9579/rambler/issues).
