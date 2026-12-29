# Rambler

Rambler is a small, entirely local voice-to-text desktop app for Linux, macOS,
and Windows, written in Rust and Incular.

See [INSTALL.md](INSTALL.md) for Linux, macOS, and Windows prerequisites and
installation commands.

```text
microphone audio -> ASR model -> cleaner model -> the app you are typing in
```

Audio capture, inference, cleanup, and clipboard integration run in one process.
There is no hosted inference API, server, Python process, automatic model download,
VAD, silence removal, or custom audio segmentation.

## Architecture

The model layer has three deliberately small pieces:

- `src/models/asr.rs` defines `SpeechRecognizer` and the Qwen3-ASR adapter.
- `src/models/cleaner.rs` owns the S1-mini cleanup model.
- `src/models.rs` connects them as `audio -> ASR -> cleaner -> output` and owns
  the long-lived model worker.

Both models load in the background as soon as the first recording starts, and are
reused for every recording. The cleaner releases its attention cache after each request.
The ASR receives the complete 16 kHz mono recording in one call. The cleaner
receives only the raw transcript and optional canonical vocabulary.

## Selecting an ASR model

Change `ASR_MODEL_NAME` in `src/models/config.rs`, then rebuild. Model selection
is intentionally compile-time only; there is no runtime picker or environment
variable.

Qwen3-ASR checkpoints use the existing adapter, so switching between compatible
Qwen sizes only requires placing the checkpoint under `assets/models/<name>/`
and changing that constant. ZipFormer XL and Parakeet are different model
architectures and checkpoint formats, not interchangeable Qwen weight names.
Trying either family requires adding one `SpeechRecognizer` implementation and
one factory arm in `src/models/asr.rs`; the recorder, pipeline, cleaner, worker,
UI, and E2E test do not need to change.

The currently selected assets are:

- `assets/models/qwen3-asr-0.6b/` for Qwen3-ASR-0.6B
- `assets/models/s1-mini-q4_k_m.gguf` for cleanup
- `assets/models/s1-mini-tokenizer.json` for the cleaner tokenizer

## Vocabulary

Add one canonical name, technical term, or phrase per non-comment line in
`assets/models/personal_dictionary.tsv`:

```text
Fanisus
Rambler Desktop
Qwen3-ASR
```

Vocabulary is applied in both useful places:

1. Qwen receives it as a canonical-spelling prompt.
2. S1-mini receives it as a constrained cleanup control line, so a future ASR
   backend without prompting can still correct likely spellings.

The cleaner is instructed to use a term only when the transcript supports it,
not to inject unrelated vocabulary into the output.

## CPU performance

Always use a native release build. Debug inference is not usable for this model.

On Ubuntu/Debian, install the native desktop/ALSA dependencies and OpenBLAS:

```bash
pkexec apt-get install build-essential pkg-config libasound2-dev libopenblas-dev \
  libxkbcommon-dev libwayland-dev libvulkan-dev
```

Then run the app:

```bash
cargo run --release
```

The repository's Cargo configuration applies native x86-64 CPU tuning, so no
shell variables or wrapper command are required. A binary built this way may not
run on an older CPU; CI builds portable ones. On x86-64, speech recognition needs
a CPU with AVX2 and FMA (2013 or newer), and Rambler says so if they are missing.

Matrix multiplication uses the fastest library each platform offers:

- Linux: OpenBLAS, through the default `qwen-blas` Cargo feature
- macOS: the built-in Accelerate framework
- Windows, and Linux without `qwen-blas`: the pure-Rust `gemm` crate, which
  needs nothing installed

Speech recognition uses up to 16 workers, configured by the compile-time
`ASR_CPU_THREADS` constant in `src/models/config.rs`.

Release builds measured with an 11-second JFK recording, after the models are
loaded:

| Machine and library | Qwen ASR | S1 cleanup | Total |
| --- | ---: | ---: | ---: |
| 16-core Ryzen laptop, Linux, OpenBLAS (earlier version) | 1.22 s | 0.82 s | 2.04 s |
| Ryzen 9 8940HX, Windows, `gemm` | 2.30 s | 1.54 s | 3.84 s |
| Same machine, Linux in Docker, OpenBLAS | 2.08 s | 2.74 s | 4.82 s |
| Same machine, Linux in Docker, `gemm` | 5.86 s | 3.44 s | 9.31 s |

Before `gemm`, a build without a system BLAS took 78.82 s for ASR. Treat these as
single local measurements, not a cross-machine benchmark.

To build on Linux without OpenBLAS, disable default features and restore the
desktop feature:

```bash
cargo run --release --no-default-features --features desktop
```

The 573 MB `qwen-asr-int8.sidecar` speeds warm model loading and reduces
duplicated memory, but qwen-asr 0.11's INT8 execution kernels are ARM-specific;
it does not make Qwen inference INT8 on this x86-64 machine.

### The bundled speech engine

`vendor/qwen-asr` is a patched copy of the `qwen-asr` crate, whose releases build
only on Unix. [PATCHES.md](vendor/qwen-asr/PATCHES.md) lists every change.

## Run

Rambler is a small dark indicator at the bottom of the screen. Tap either Ctrl
key once, then press Ctrl again and keep holding while you speak. When you let
go, the cleaned text is pasted where your cursor is, in any app. Esc throws the
recording away. A single hold or plain double-tap does nothing, and normal
shortcuts such as Ctrl+C pass through unchanged.

The bars follow your voice while recording and move slowly while Rambler works.
Pasting borrows the clipboard for a moment and then puts back what was there. If
Rambler cannot paste, the text stays on the clipboard and the indicator says so.

Point at the indicator for three buttons: record hands-free, copy the last
transcript again, and settings. Hands-free recording shows ✕ to cancel and ✓ to
finish. Drag the indicator to move it. It returns to the bottom center when
Rambler restarts.

On the first start the indicator offers the one-time model download (2.4 GB) and
shows its progress. An interrupted download continues where it stopped.

Settings holds the shortcut and paste switches, vocabulary, theme, always-on-top,
the model check and download, and Quit. Preferences persist in
`assets/settings.json`; vocabulary changes apply to the next recording without
reloading the models. Animations respect the system's reduced motion preference.

Outside a project directory, models and preferences live in
`%LOCALAPPDATA%\Rambler` on Windows, `~/Library/Application Support/Rambler` on
macOS, and `~/.local/share/rambler` (or `$XDG_DATA_HOME/rambler`) on Linux.

The Ctrl gesture works on Linux, macOS, and Windows, and needs no setup on
Windows. On Linux, the global Ctrl gesture reads keyboard events without grabbing or
blocking them, and pastes through a virtual keyboard. Install the device-access
rule for both once:

```bash
pkexec install -m 0644 packaging/72-rambler-keyboard.rules /etc/udev/rules.d/72-rambler-keyboard.rules
pkexec udevadm control --reload-rules
pkexec udevadm trigger --subsystem-match=input --subsystem-match=misc
```

Install it again if you have the version from before pasting was added. No
environment variables or elevated privileges are needed when running Rambler
afterward. On Wayland, the compositor decides where the indicator appears.

Set `RAMBLER_PROFILE=1` when measuring model load, ASR, cleanup, and total
latency. `RAMBLER_DEBUG_TRANSCRIPT=1` prints the raw ASR text. These flags do not
select or alter the model pipeline.

## End-to-end audio check

On Linux, use the constrained runner for builds and tests. It places the entire
command and its descendants in a systemd user cgroup with a **6 GiB soft limit,
8 GiB hard limit, no swap, and a 20-minute timeout**. Cargo defaults to two build
jobs; tests run serially so they cannot load multiple model pairs at once.
The runner reports peak cgroup memory, including subprocesses and file cache,
and fails if a systemd user session is unavailable rather than running uncapped.

```bash
scripts/test-constrained.sh
scripts/test-constrained.sh cargo clippy --all-targets --locked -- -D warnings
```

The ignored Rust test decodes and resamples a WAV, submits it through the same
worker/channel path as the record button, and requires non-empty cleaned output:

```bash
RAMBLER_E2E_WAV=/path/to/speech.wav \
  RAMBLER_PROFILE=1 \
  scripts/test-constrained.sh cargo test --release --locked \
    --no-default-features --features qwen-blas --test e2e_audio \
    speech_pipeline -- --ignored --nocapture
```

This runs both the single-recording check and a five-recording memory regression
check. After two warmup requests, RSS may grow by at most 128 MiB; the cgroup
enforces the absolute memory budget throughout model loading and inference.
Each worker reply also has a five-minute timeout. The headless feature flags
avoid compiling or loading Incular and GPU dependencies for model-only tests.

Override the limits explicitly for another machine with
`RAMBLER_TEST_MEMORY_HIGH`, `RAMBLER_TEST_MEMORY_MAX`, and
`RAMBLER_TEST_TIMEOUT` (for example `4G`, `6G`, and `10m`). These limits apply
only to the command launched by the runner. On other platforms, run Cargo
directly with equivalent OS resource controls; the Linux runner is required
for the hard limits above.

To exercise five native indicator/settings resize roundtrips and save a settings
screenshot without loading the models:

```bash
RAMBLER_CAPTURE=/tmp/rambler-settings.png RAMBLER_CAPTURE_SETTINGS=1 \
  RAMBLER_CAPTURE_ROUNDTRIP=1 RAMBLER_CAPTURE_EXIT=1 \
  scripts/test-constrained.sh cargo run --locked
```

To capture the copy animation for visual QA, add `RAMBLER_CAPTURE_COPY=1` and
`RAMBLER_CAPTURE_SEQUENCE=/tmp/rambler-copy-frames` to the capture command
(omit `RAMBLER_CAPTURE_SETTINGS` and `RAMBLER_CAPTURE_ROUNDTRIP`). This previews
the success animation without changing the clipboard or loading model weights.

`RAMBLER_CAPTURE_STATE` captures the indicator in one state (`setup`,
`downloading`, `ready`, `menu`, `recording`, `handsfree`, `processing`, `notice`,
or `error`), and
`RAMBLER_CAPTURE_THEME` sets `light` or `dark`. A debug build exits with an error
when content does not fit its container.

Additional ignored tests in `tests/e2e_audio.rs` cover vocabulary names and a
larger fixture matrix when those WAV directories are available.

## Continuous integration

`.github/workflows/ci.yml` runs on Linux, Windows, and macOS. Every push to
`master` and every pull request checks formatting and lints, runs the tests, and
opens the real app to photograph every state of the indicator. Pushes, weekly runs, and
manual runs also download the real models, transcribe a recording, and build
release binaries. Screenshots and binaries are attached to each run.

## Project layout

- `src/audio.rs` - microphone capture, mono conversion, and 16 kHz resampling
- `src/models.rs` - worker and simple end-to-end model pipeline
- `src/models/` - ASR adapter, cleaner, config, paths, and vocabulary
- `src/ctrl_shortcut.rs` - global tap-then-hold Ctrl gesture
- `src/model_download.rs` - resumable model downloads
- `src/main.rs` - Settings page, native window controls, and worker hand-off
- `src/pill.rs` - the indicator and its states
- `src/output.rs` - pasting into the active app and restoring the clipboard
- `src/overlay.rs` - keeps the indicator from taking focus on Windows
- `src/preferences.rs` - persistent settings
- `tests/ui/` - window lifecycle and settings navigation checks
- `tests/e2e_audio.rs` - real worker-path audio tests
- `scripts/test-constrained.sh` - Linux memory- and time-limited command runner
- `vendor/qwen-asr/` - patched speech engine
- `assets/models/` - local model assets and vocabulary
