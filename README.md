# Mic FX for Windows

Runs a microphone through a denoiser, gate, EQ, compressor, de-esser and limiter and sends
the result to a virtual microphone that Discord, OBS and other apps can pick. The Windows
counterpart of the Omarchy plugin `omarchy-micfx`: same sections, same signal order, and
settings and presets saved under the same names so a preset file works on both.

## For users

1. Install [VB-Cable](https://vb-audio.com/Cable/) (free) and restart.
2. Run `MicFX-Setup.exe`. It installs for your Windows account only, no admin rights.
   Windows will warn that the file is not signed: "More info", then "Run anyway".
3. In Discord, OBS and so on, choose "CABLE Output" as the microphone.

Mic FX refuses to install or start without VB-Cable and shows where to get it.
Closing the window sends it to the tray, Quit is in the tray menu.
Uninstall from Windows' installed apps list.

## Building

Built on Linux, no Windows toolchain needed on the target machine:

```bash
cargo xwin build --release --target x86_64-pc-windows-msvc -p micfx
cp target/x86_64-pc-windows-msvc/release/micfx.exe dist/MicFX-Setup.exe
```

The setup file is the app itself under another name. Started as anything with "setup" in
the file name (or with `--install`) it copies itself to
`%LOCALAPPDATA%\Programs\Mic FX\MicFX.exe` instead of opening the window.

## Layout

- `dsp` is the effect chain in plain Rust, no Windows in it. `cargo test -p micfx_dsp --release`
  runs it against numbers measured on the Linux chain.
- `app` is the program: `engine_win.rs` (WASAPI), `ui.rs` (egui), `system.rs` (tray, start
  with Windows, single instance), `install.rs`, `cable.rs` (VB-Cable check).
  On Linux it builds with a fake engine, so the window can be worked on there:
  `cargo run -p micfx`.
- `probe` and `step2` are the measuring tools used to find the delays below.
- `scripts` are the PowerShell helpers used to test on a remote Windows PC over ssh.

## Flags

- `--check` prints whether VB-Cable is there
- `--pretend-no-cable` to see the install prompt
- `--input "loopback:<output name>"` processes what an output plays, for testing without a microphone
- `--headless <seconds>` runs without a window and prints levels
- `--hidden` starts in the tray
- `--install`, `--uninstall`, each with `--silent`; `--install --silent --autostart`

## Notes

- Signal path: low cut, input gain, denoise, gate, EQ, compressor, de-esser, limiter.
- VB-Cable adds about 80 ms on its own. That only affects what others hear. "Hear myself"
  goes straight to the headphones and stays at roughly 7 to 15 ms inside the program.
- Audio setup must stay off the window's thread: WASAPI wants multithreaded COM and the
  window refuses to open after that. Device lists are fetched on a helper thread.
- The gate listens to 100 Hz to 8 kHz. The Linux plugin's gate turned out to be nearly deaf
  above a few kHz, so thresholds do not carry over one to one.
- Compressor and de-esser match the Linux chain to 0.1 dB on test tones.
- Processing the real microphone in place (an APO, like Equalizer APO) was tried and dropped:
  it means switching off a Windows audio protection on every machine.
