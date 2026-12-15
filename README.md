<p align="center">
  <img src="crates/rf-app/assets/dsexplorer-wordmark.svg" alt="DS Explorer" width="420">
</p>

<p align="center">
  <b>A fast file explorer for Windows, by <a href="https://shivam-dynamic.vercel.app">Shivam Dynamic</a>.</b><br>
  Written in Rust, drawn on the GPU, built to never freeze.
</p>

---

## What it is

DS Explorer replaces Windows File Explorer. Folders open instantly even with 100,000 files in them, copies run several
files at once, and a slow network drive or a stuck disk never freezes the window.

The first time you start it, DS Explorer asks whether it should be your **default file explorer**. If you say yes,
these open in DS Explorer instead of File Explorer:

- folders you double-click on the desktop or in other programs
- **Win+E**
- **This PC** and the **Recycle Bin**
- the File Explorer windows that other programs, the taskbar or **Start search** open

You can change this any time in **Settings › Advanced**. Uninstalling DS Explorer gives everything back to Windows.

## Highlights

- **Tabs and panes**: as many folders as you like in one window, side by side.
- **Fast copy engine**: many files at once, tuned per disk (NVMe, SATA SSD, hard disk, USB stick, network share);
  moves on the same drive are instant renames; one list for every name that already exists; pause, speed limit, and a
  copy that picks up where it stopped if the PC crashes.
- **Search by name** across all your drives as you type.
- **Space to preview** images, videos, PDFs, documents, code and archives (DirectLook).
- **Archives as folders**: zip, 7z, rar, tar and more, opened and extracted without another program.
- **Open and Save dialogs**: other programs' file dialogs can be DS Explorer too (optional).
- **Themes**, a dark and a light look, and more than 1,900 themes to install.
- **Ferry**: send files to your other computers on the same network (optional, off by default).

## Install

Download the latest `Setup.exe` from the [Releases page](https://github.com/kavathiya-ayush/shivam-dynamic-explorer/releases).
It installs for your user only (no administrator rights) and updates itself.

### Build it yourself

You need [Rust](https://rustup.rs) and the Visual Studio 2022 Build Tools with the **Desktop development with C++**
workload.

```powershell
cargo build --release -p rf-app -p rf-dialog -p rf-shellguard
.\scripts\install.ps1 -NoBuild
```

The programs are in `target\release\` (`dsexplorer.exe` is the app). `scripts\install.ps1 -Uninstall` removes it.

To try a change without touching your own settings:

```powershell
$env:DSEXPLORER_CONFIG_DIR = "$env:TEMP\ds-test"; $env:DSEXPLORER_MULTI_INSTANCE = "1"
cargo run -p rf-app --bin dsexplorer -- C:\some\folder
```

## Privacy

No telemetry, no analytics, no accounts. The few connections DS Explorer can make (updates, the add-on and theme
lists, an optional weather widget) are listed in [PRIVACY.md](PRIVACY.md).

## Links

- Website: <https://shivam-dynamic.vercel.app>
- Source code and issues: <https://github.com/kavathiya-ayush/shivam-dynamic-explorer>

## License

MIT, see [LICENSE](LICENSE). DS Explorer is based on the open-source project rustyfiles; the third-party libraries,
fonts and icons it uses keep their own licenses.
