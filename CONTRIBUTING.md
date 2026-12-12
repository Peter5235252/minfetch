# Contributing to minfetch

Thanks for helping out! The most useful contribution is simple: **more distro
logos**. minfetch deliberately ships a small set of authentic, colored ASCII
logos, and there is no realistic way one person can draw them for every distro.

## Add a distro logo

1. **Add the art** to `src/logos.zig`:

   ```zig
   pub const mydistro = Logo{ .lines = &.{
       "\x1b[38;5;4m      /\\      ",
       "\x1b[38;5;6m     /  \\     ",
       "\x1b[38;5;4m    /    \\    ",
   } };
   ```

   - Keep every line an array element, including blank lines.
   - Colors are plain ANSI SGR escapes (`\x1b[38;5;Nm` or truecolor
     `\x1b[38;2;R;G;Bm`). End a line with a color escape when the next line
     continues in the same color; minfetch intentionally does not reset between
     logo lines so gradients and multi-colour art work.
   - `--no-color` strips the escapes automatically, so no extra work is needed.
   - Keep art at a reasonable width. The info column starts after the widest
     logo line, so very wide art needs a wide terminal.

2. **Map the distro ID** in `selectLogo` in `src/main.zig`:

   ```zig
   if (eql(id, "mydistro")) return logos.mydistro;
   ```

   The ID is the `ID=` field from `/etc/os-release` (check it with
   `grep ^ID= /etc/os-release`). No other detection is needed.

3. **Test it**:

   ```sh
   zig build run --release=fast
   ./zig-out/bin/minfetch --no-color
   script -qc './zig-out/bin/minfetch' /dev/null   # check the colors
   ```

   Make sure the columns line up, the art is not cut off, and nothing leaks
   color into the info column.

4. **Credit the source.** Do not submit art you did not create or that is not
   MIT-compatible. If the logo comes from another project, add the project,
   URL and copyright holder to `NOTICE`, and add the distro to the list in
   `README.md`.

## Other ways to help

- Add package counting for another package manager (rpm, xbps, nix, ...).
- Improve hardware detection (multi-GPU, ARM, containers).
- Report wrong values on your distro, with the output of `minfetch` and the
  relevant `/proc` or `/sys` file.

## Guidelines

- Keep the philosophy: no subprocesses, no config files, no dependencies.
- Prefer small, focused changes. One distro per pull request is perfect.
- Run `zig build test` before opening a pull request.

By contributing you agree that your changes are licensed under the MIT
License (see `LICENSE`).
