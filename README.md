# minfetch

A tiny, fast system information tool for Linux, macOS and Windows, written in Rust.

fastfetch without the features you never asked for. One binary, no
dependencies, no shelling out — it reads system data directly, prints,
and exits in about **3 ms** on Linux. On the first interactive run it asks once
which fields you want and remembers the answer.

```
           .-------------------------:                   csemanpeter@cachyos-desktop
          .+=========================.                   ───────────────────────────
         :++===++==================-       :++-          OS          CachyOS
        :*++====+++++=============-        .==:          Host        Hyrican PC H310M-R R2.0
       -*+++=====+***++==========:                       Board       ASUSTeK COMPUTER INC. PRIME H310M-R R2.0
      =*++++========------------:                        BIOS        9023 (11/12/2019)
     =*+++++=====-                     ...               Kernel      7.3.8-1-cachyos x86_64
   .+*+++++=-===:                    .=+++=:             Init        systemd
  :++++=====-==:                     -*****+             Uptime      14h 39m
 :++========-=.                      .=+**+.             Load        0.64 0.50 0.64
.+==========-.                          .                Processes   312
 :+++++++====-                                .--==-.    Packages    1474 (pacman), 2 (flatpak)
  :++==========.                             :+++++++:   Shell       fish
   .-===========.                            =*****+*+   Desktop     KDE
    .-===========:                           .+*****+:   Session     Wayland
      -=======++++:::::::::::::::::::::::::-:  .---:     Terminal    konsole
       :======++++====+++******************=.            Locale      hu_HU.UTF-8
        :=====+++==========++++++++++++++*-              Timezone    Europe/Budapest
         .====++==============++++++++++*-               Display     1920x1080 (DP-3)
          .===+==================+++++++:                CPU         Intel(R) Core(TM) i5-8500 (6C/6T) @ 0.80-4.10 GHz [performance]
           .-=======================+++:                 Cache       L1d 32 KiB · L1i 32 KiB · L2 256 KiB · L3 9 MiB
             ..........................                  GPU         NVIDIA Corporation TU116 [GeForce GTX 1660 SUPER] [nvidia]
                                                         Memory      7.2 GiB / 15.5 GiB (46%)
                                                         Swap        1.7 GiB / 15.5 GiB
                                                         Disk        279.4 GiB / 464.4 GiB (63%) - ext4
                                                         Network     enp3s0 192.168.1.8, tailscale0 100.126.18.79
                                                         Temp        44 °C (coretemp)
```

## Philosophy

- **No subprocesses.** Linux reads `/proc` and `/sys` directly; macOS uses
  sysctl, libproc, CoreGraphics and IOKit; Windows calls the Win32 API and the
  registry. No `lspci`, `df`, `uname` or `system_profiler` forks.
- **No runtime dependencies.** A stripped, self-contained binary of well
  under a megabyte.
- **Config only if you want it.** The first interactive run offers a setup
  screen and saves your choices. Until then, colors come from
  `/etc/os-release` and the logo is picked by distro ID.
- **Honest.** If something cannot be read, the line is simply omitted.
- **Small source.** A shared core in `main.rs` and `logos.rs`, with a small
  platform reader per OS under `src/sys/`.

## Supported distros

Colored, full-size ASCII logos are included for:

**AlmaLinux** · **Alpine Linux** · **AnduinOS** · **Arch Linux** · **Artix Linux** ·
**Bazzite** · **BigLinux** · **CachyOS** · **CentOS** · **Chimera Linux** ·
**Debian** · **Devuan** · **EndeavourOS** · **Fedora** · **Garuda Linux** ·
**Gentoo** · **Kali Linux** · **KDE neon** · **Linux Mint** · **LMDE** ·
**Manjaro** · **MX Linux** · **NixOS** · **Nobara Project** · **Omarchy** ·
**Parrot OS** · **PikaOS** · **Pop!_OS** · **Proxmox** · **Qubes OS** ·
**Raspberry Pi OS** · **Red Hat Enterprise Linux** · **Rocky Linux** ·
**Slackware** · **Solus** · **SteamOS** · **TUXEDO OS** · **Ubuntu** ·
**Void Linux** · **Zorin OS** · **macOS** · **Windows**

Anything else gets a generic Tux logo. A few alternative IDs also resolve:
`manjaro-arm`, `alma`, `pika`, `redhat`, `osx` and `win`. Adding a distro only
takes a few lines — see [CONTRIBUTING.md](CONTRIBUTING.md). New logos are very
welcome: covering every distro out there is a community effort, not a
one-person job.

## Build

Requires [Rust](https://www.rust-lang.org) 1.85 or newer.

```sh
git clone https://github.com/Peter5235252/minfetch.git
cd minfetch
cargo build --release
./target/release/minfetch        # minfetch.exe on Windows
```

On Linux and macOS, install it somewhere on your `PATH`:

```sh
sudo install -Dm755 target/release/minfetch /usr/local/bin/minfetch
```

on Windows, copy `target\release\minfetch.exe` to a directory on your `PATH`,
or let cargo do it on any platform:

```sh
cargo install --path .
```

Every push is built and tested on Linux, macOS and Windows in GitHub Actions
(`.github/workflows/ci.yml`). Only `libc` is needed, and only on Unix; the
Windows build uses no external crates.

## Usage

```
minfetch [options]

  -h, --help       Show this help text
  -v, --version    Show the version
      --no-color   Disable colors
      --no-logo    Hide the distro logo
      --logo <id>  Force a logo by ID, or "none" to hide it
      --list-logos List the available logo IDs
      --test-logos Print every logo once for inspection
      --debug      Show detected values on stderr
      --setup      Reopen the interactive setup screen
```

Colors are disabled automatically when stdout is not a terminal, or when
`NO_COLOR` is set.

### Customizing the report

The first time you run `minfetch` in a terminal, it opens a setup screen. Move
with the arrow keys or `hjkl`, toggle with `space`, enable everything with `a`,
disable everything with `n`, save with `Enter`, and cancel with `q`.

Reopen it whenever you like:

```sh
minfetch --setup
```

The choices are saved to `$XDG_CONFIG_HOME/minfetch/config`, or
`~/.config/minfetch/config` when `XDG_CONFIG_HOME` is unset. On Windows the
config lives in `%APPDATA%\minfetch\config` (falling back to
`%USERPROFILE%\.config\minfetch\config`). The file is plain text and can be
edited by hand:

```
logo = true
color = true
fields = os,host,board,bios,kernel,init,uptime,load,processes,packages,shell,desktop,session,terminal,locale,timezone,display,cpu,cache,gpu,memory,swap,disk,network,battery,temp
```

Only the IDs listed in `fields` are shown; `logo` and `color` control the
distro art and ANSI colors. Command-line flags such as `--no-color`,
`--no-logo` and `--logo <id>` always override the file.

Two environment variables help automation and testing:

- `MINFETCH_NO_SETUP=1` skips the first-run setup screen.
- `MINFETCH_CONFIG=/path/to/file` uses a different config file.

### Testing logos

To see every bundled logo, without needing those distros installed:

```sh
minfetch --test-logos            # all logos, colored
minfetch --test-logos --no-color # same, plain
minfetch --logo ubuntu           # preview one logo on your own machine
minfetch --logo=none             # hide the logo
minfetch --list-logos            # which IDs can be forced
```

To check why a particular logo was chosen, ask for the detection details:

```sh
minfetch --debug
```

`--debug` writes the `os-release` ID, `ANSI_COLOR`, chosen logo and color state
to stderr, leaving the normal report on stdout untouched.

## What it shows

OS, host, board, BIOS, kernel, init system, uptime, load average, process
count, packages, shell, desktop, session type, terminal, locale, timezone,
display, CPU (model, cores/threads, frequency range, governor, caches), GPU
and driver, memory, swap, root-disk usage and filesystem, network interfaces
with IPv4 addresses, battery, and CPU temperature.

Every line is optional: if a value cannot be read, the line is omitted.
The table below lists the Linux sources; the macOS and Windows backends fill
the same fields from their native APIs (sysctl, IOKit, CoreGraphics, libproc,
Win32, the registry, WMI-adjacent APIs such as `GetAdaptersInfo` and
`GetSystemPowerStatus`). Platform-specific fields that have no equivalent are
omitted: for example `Init` and `Temp` on Windows, and `Temp` on macOS.

| Line       | Source (Linux)                                                |
|------------|---------------------------------------------------------------|
| OS         | `/etc/os-release`                                             |
| Host       | `/sys/devices/virtual/dmi/id/{sys_vendor,product_name}`       |
| Board      | `/sys/devices/virtual/dmi/id/{board_vendor,board_name}`       |
| BIOS       | `/sys/devices/virtual/dmi/id/{bios_version,bios_date}`        |
| Kernel     | `/proc/sys/kernel/osrelease`                                  |
| Init       | `/sbin/init` symlink, `/run/systemd`, `/run/openrc`, `/run/runit`, `/run/dinit`, `/run/s6-rc` |
| Uptime     | `/proc/uptime`                                                |
| Load       | `/proc/loadavg`                                               |
| Processes  | `/proc/<pid>` directories                                     |
| Packages   | pacman, dpkg and apk databases; flatpak and snap when present |
| Shell      | `$SHELL`                                                      |
| Desktop    | `$XDG_CURRENT_DESKTOP`, `$DESKTOP_SESSION`                    |
| Session    | `$XDG_SESSION_TYPE`                                           |
| Terminal   | `$TERM_PROGRAM`, then parent-process walk via `/proc`         |
| Locale     | `$LC_ALL`, `$LANG`                                            |
| Timezone   | `/etc/localtime` symlink, `/etc/timezone`                     |
| Display    | `/sys/class/drm/*/modes`, connected connectors                |
| CPU        | `/proc/cpuinfo`, `cpufreq`                                    |
| Cache      | `/sys/devices/system/cpu/cpu0/cache`                          |
| GPU        | `/sys/class/drm`, driver link, names from `pci.ids`           |
| Memory     | `/proc/meminfo`                                               |
| Swap       | `/proc/meminfo`                                               |
| Disk       | `statfs("/")`, filesystem type from `/proc/mounts`            |
| Network    | `/sys/class/net`, `SIOCGIFADDR` via `ioctl`                   |
| Battery    | `/sys/class/power_supply/*`                                   |
| Temp       | `/sys/class/hwmon/*/temp*_input`, preferred CPU sensor        |

## Credits

The distro ASCII art is adapted from [neofetch](https://github.com/dylanaraps/neofetch),
[fastfetch](https://github.com/fastfetch-cli/fastfetch) and
[hyfetch](https://github.com/hykilpikonna/hyfetch), all MIT licensed.
See [NOTICE](NOTICE) for the full attribution and license text.

## Contributing

Bug reports, new distro IDs and especially new ASCII logos are welcome.
Read [CONTRIBUTING.md](CONTRIBUTING.md) — adding a distro is a small,
self-contained change.

## License

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
