# AudioFX

Makes your microphone sound good everywhere on Windows and Linux. AudioFX cleans up your voice with
noise removal, a gate, EQ, compression, a de-esser and a limiter, then hands it to Discord,
OBS, games and VR apps through a virtual microphone.

- Several mics at once, mixed together. Handy when you go in and out of VR: the desk mic and
  the headset mic can both be live, and an unplugged one just drops out.
- Several speakers at once. Tick your desk speakers and your VR headset and both play.
- VST3 plugins after the built-in effects, for a pitch shifter or anything else you like.
- Presets per mic, a test recorder, hear yourself, an app music channel for streaming, and
  sharing an app's sound with the people you're talking to.

## Install

1. Download `AudioFX-Setup.exe` from the [latest release](https://github.com/deltarooo/AudioFX/releases/latest).
2. Run it. Windows warns that the file isn't signed: click "More info", then "Run anyway".
   AudioFX installs for your Windows account only and needs no admin rights.
3. AudioFX opens its setup:
   - **Install the virtual microphone.** One click downloads VB-Cable, a free driver from
     [vb-audio.com](https://vb-audio.com/Cable/), and runs its installer. Windows asks for
     permission once. If CABLE Output doesn't show up afterwards, restart the PC.
   - **Choose your mic.**
   - **Pick CABLE Output in your apps.**

The ? button in AudioFX opens the full guide at any time.

## Install on Linux

Works on any distro with PipeWire or PulseAudio, Omarchy included. AudioFX makes its own
virtual microphone, called AudioFX Microphone, so there is nothing else to install.

```
curl -LO https://github.com/deltarooo/AudioFX/releases/latest/download/AudioFX-Setup-linux
chmod +x AudioFX-Setup-linux
./AudioFX-Setup-linux
```

It installs into `~/.local/share/AudioFX`, adds itself to your app launcher, starts when you
log in and sits in the tray. Closing the window keeps it running, Quit is in the tray menu.
Pick AudioFX Microphone as the mic in your apps.

Not on Linux yet: the music channel, app sharing, playing on several speakers at once, and
plugin windows. `~/.local/share/AudioFX/audiofx --uninstall` removes it again.

## Pointing your apps at it

| App | Where | Choose |
| --- | --- | --- |
| Discord | User Settings, Voice & Video, Input Device | CABLE Output |
| OBS | Settings, Audio, Mic/Auxiliary Audio | CABLE Output |
| VRChat | Settings, Audio, Microphone | CABLE Output |
| SteamVR | Settings, Audio, microphone device | CABLE Output |
| Windows | Settings, System, Sound, Input | CABLE Output |

In Discord, turn off Noise Suppression, Echo Cancellation, Automatic Gain Control and
automatic input sensitivity. AudioFX already does that work, and doing it twice makes a
voice sound hollow. Leave OBS's own noise filters off the CABLE Output source too.

Never make CABLE Input your default speaker, or everything plays into the cable and you
hear nothing.

## Plugins

Install a VST3 plugin the usual way, into `C:\Program Files\Common Files\VST3`, then click
**+ Plugin** under the effects and pick it. Click a plugin's tile to open its window, its
settings are saved with the mic and in presets. A preset saved without plugins leaves the ones
you have in place.

## Troubleshooting

- **Nobody hears me.** The app's microphone has to be CABLE Output, the pill at the top of
  AudioFX has to say Live, and your mic has to be live on the left.
- **My voice cuts in and out.** The gate is too high. Click Gate and lower the threshold.
- **Crackling.** Close programs that take the mic for themselves, and set the mic to
  48000 Hz in the Windows sound control panel.
- **Others hear an echo.** Turn off Hear myself, or use headphones.

## Updates

AudioFX checks this repo's releases every few hours. When a new version is out, a pill
appears at the top: one click downloads it, a second installs it and restarts AudioFX.
Settings, presets and recordings stay.

## Uninstall

Windows Settings, Apps, Installed apps, AudioFX. VB-Cable is a separate program and stays
until you remove it the same way.

## Building

Needs Rust, and on Linux the libpulse headers (`libpulse-dev` on Ubuntu, `libpulse` on Arch).

```
cargo build --release -p audiofx
```

`target/release/audiofx.exe` (or `audiofx` on Linux) is both the app and its installer: renamed to anything with
"setup" in the name, or started with `--install`, it installs itself instead of opening.

## Releasing

Bump `version` in `app/Cargo.toml`, commit, then tag and push:

```
git tag v0.3.0
git push origin main v0.3.0
```

The release workflow builds on Windows and Linux, runs the tests and publishes
`AudioFX-Setup.exe` and `AudioFX-Setup-linux` as the release. Installed copies pick it up on their next check.

## License

MIT. VB-Cable is made by VB-Audio and has its own license, which is why AudioFX downloads
it from their site instead of bundling it.
