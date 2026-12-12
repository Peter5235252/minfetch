# minfetch

A tiny, fast system information tool for Linux, written in Zig.

fastfetch without the features you never asked for. One binary, no config,
no dependencies, no shelling out — it reads `/proc` and `/sys` directly,
prints, and exits in about **3 ms**.

```
           .-------------------------:                   csemanpeter@cachyos-desktop
          .+=========================.                   ───────────────────────────
         :++===++==================-       :++-          OS         CachyOS
        :*++====+++++=============-        .==:          Host       Hyrican PC H310M-R R2.0
       -*+++=====+***++==========:                       Kernel     7.3.8-1-cachyos x86_64
      =*++++========------------:                        Uptime     14h 15m
     =*+++++=====-                     ...               Packages   1472 (pacman)
   .+*+++++=-===:                    .=+++=:             Shell      fish
  :++++=====-==:                     -*****+             Desktop    KDE
 :++========-=.                      .=+**+.             Terminal   konsole
.+==========-.                          .                Display    1920x1080
 :+++++++====-                                .--==-.    CPU        Intel(R) Core(TM) i5-8500 (6) @ 4.10 GHz
  :++==========.                             :+++++++:   GPU        NVIDIA Corporation TU116 [GeForce GTX 1660 SUPER]
   .-===========.                            =*****+*+   Memory     6.7 GiB / 15.5 GiB (43%)
    .-===========:                           .+*****+:   Swap       1.7 GiB / 15.5 GiB
      -=======++++:::::::::::::::::::::::::-:  .---:     Disk       279.3 GiB / 464.4 GiB (63%)
       :======++++====+++******************=.
        :=====+++==========++++++++++++++*-
         .====++==============++++++++++*-
          .===+==================+++++++:
           .-=======================+++:
             ..........................
```

## Philosophy

- **No subprocesses.** Everything comes from `/proc`, `/sys` and a single
  `statfs` call. No `lspci`, `df` or `uname` forks.
- **No dependencies.** A static, stripped binary of well under a megabyte.
- **No config.** Colors come from `/etc/os-release`; the logo is picked by
  distro ID. There is nothing to configure and nothing to theme.
- **Honest.** If something cannot be read, the line is simply omitted.
- **Small source.** Three files: `main.zig`, `logos.zig`, `build.zig`.

## Supported distros

Colored, full-size ASCII logos are included for:

**Arch Linux** · **CachyOS** · **Chimera Linux** · **Debian** · **Fedora** ·
**Garuda Linux** · **Gentoo** · **Linux Mint** · **MX Linux** · **NixOS** ·
**Pop!_OS** · **Ubuntu** · **Void Linux**

Anything else gets a generic Tux logo. Adding a distro only takes a few lines —
see [CONTRIBUTING.md](CONTRIBUTING.md). New logos are very welcome: covering
every distro out there is a community effort, not a one-person job.

## Build

Requires [Zig](https://ziglang.org) 0.17.1 or newer.

```sh
git clone https://github.com/Peter5235252/minfetch.git
cd minfetch
zig build --release=fast
./zig-out/bin/minfetch
```

Install it somewhere on your `PATH`:

```sh
sudo install -Dm755 zig-out/bin/minfetch /usr/local/bin/minfetch
```

or rebuild with an install prefix:

```sh
zig build --release=fast --prefix ~/.local
```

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
```

Colors are disabled automatically when stdout is not a terminal, or when
`NO_COLOR` is set.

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

OS, host, kernel, uptime, packages, shell, desktop, terminal, display,
CPU, GPU, memory, swap and root-disk usage.

| Line     | Source                                                        |
|----------|---------------------------------------------------------------|
| OS       | `/etc/os-release`                                             |
| Host     | `/sys/devices/virtual/dmi/id`                                 |
| Kernel   | `/proc/sys/kernel/osrelease`                                  |
| Uptime   | `/proc/uptime`                                                |
| Packages | `/var/lib/pacman/local`, `/var/lib/dpkg/status`, `/lib/apk/db/installed` |
| Shell    | `$SHELL`                                                      |
| Desktop  | `$XDG_CURRENT_DESKTOP`, `$DESKTOP_SESSION`                    |
| Terminal | `$TERM_PROGRAM`, then parent-process walk via `/proc`         |
| Display  | `/sys/class/drm/*/modes`                                      |
| CPU      | `/proc/cpuinfo`, `cpufreq`                                    |
| GPU      | `/sys/class/drm`, names resolved from `pci.ids` when present  |
| Memory   | `/proc/meminfo`                                               |
| Disk     | `statfs("/")`                                                 |

## Credits

The distro ASCII art is adapted from [neofetch](https://github.com/dylanaraps/neofetch)
and [fastfetch](https://github.com/fastfetch-cli/fastfetch), both MIT licensed.
See [NOTICE](NOTICE) for the full attribution and license text.

## Contributing

Bug reports, new distro IDs and especially new ASCII logos are welcome.
Read [CONTRIBUTING.md](CONTRIBUTING.md) — adding a distro is a small,
self-contained change.

## License

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
