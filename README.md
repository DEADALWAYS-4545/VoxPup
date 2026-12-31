# VoxPup

A lightweight native Rust PNGTuber app inspired by **Fugi Reactive Images** that reacts in real time to your microphone and lets you swap and customize your avatar images and animated GIFs directly inside the app.

## Download & Install (Windows)

- **Latest Stable Installer:** [VoxPup-Setup.exe](https://github.com/DEADALWAYS-4545/VoxPup/releases/latest/download/VoxPup-Setup.exe)
- **All Releases (Stable & Beta):** [GitHub Releases](https://github.com/DEADALWAYS-4545/VoxPup/releases)

The installer preserves your settings and avatars across updates and repairs.

## Features

- **Editable Fugi-style Image Slots** (`Images` tab)
  - Separate slots for **Inactive / Idle**, **Speaking / Active**, **Idle Blink**, and **Speaking Blink**
  - Click **Browse...** (`PNG`, `JPG`, `WebP`, `GIF`) or **drag & drop** image files directly onto any slot
  - Built-in procedural mascot avatars work out of the box before you upload your own art
- **Real-time Microphone Reactivity** (`Mic` tab)
  - Input device selector + refresh + mute toggle
  - Live animated volume bar with activation threshold marker
  - Adjustable **Threshold**, **Mic Gain**, and **Speaking Hold Time** (prevents mouth flicker between words)
  - **Hold to Test Speak** button for testing animations without talking
- **Discord / Fugi Reactive Effects** (`Effects` tab)
  - **Inactive Brightness** (dim when quiet, classic Fugi feel)
  - **Bounce Height** + optional continuous bob while speaking
  - **Pop Scale on Speak**, overall **Scale**, **X/Y Offset**, and **Flip Horizontal**
  - **Mask Mode** (default `Full PNG`): optionally switch to `Rounded` or `Circle`
  - **Speaking Ring** (optional, off by default): customizable color and width
  - Configurable auto **Blinking** interval and duration
- **OBS / Stage Mode** (`Stage` tab)
  - Background presets: `Dark`, `Transparent`, `Green Screen`, `Blue Screen`, `Magenta`, or `Custom`
  - **Always on Top** window toggle
  - Press `Tab` (or click **OBS Mode**) to hide all controls for clean capture; press `Tab` / `Esc` or double-click the stage to bring controls back
- **Auto-saved Settings**
  - Persisted automatically to `%APPDATA%\voxpup\voxpup\config\config.json`
- **Auto-Updater & Release Pipeline**
  - Built-in GitHub Releases updater with **Stable** and **Beta** channels (`Updates` section in the panel)
  - Optional auto-check on startup, release notes preview, **SHA-256** verification, and silent **Update & Restart**
  - Diagnostics logged to `%LOCALAPPDATA%\VoxPup\update.log`
  - Windows installer built with Inno Setup 6 (**Install**, **Update**, **Repair**, and **Uninstall** while keeping your settings)

## Build & Run

```powershell
# Build (automatically closes a running instance first)
.\build.ps1 -Run
```

Or run the already-compiled executable:

```powershell
.\target\release\voxpup.exe
```

## Build Windows Installer

Requires [Inno Setup 6](https://jrsoftware.org/isinfo.php):

```powershell
.\scripts\build-installer.ps1
```

Outputs are written to `dist/` (`VoxPup-Setup-<version>.exe`, `VoxPup-Setup.exe`, and `.sha256`).

## Releases (GitHub Actions)

- Pushing to `main` automatically builds and publishes a **Beta** pre-release (`vX.Y.(Z+1)-beta.<run>`).
- Pushing a version tag (`vX.Y.Z`) builds and publishes a **Stable** release:

```powershell
git tag v0.1.0
git push origin v0.1.0
```
