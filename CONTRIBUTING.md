# Contributing to minfetch

Thanks for helping out! The most useful contribution is simple: **more distro
logos**. minfetch deliberately ships a small set of authentic, colored ASCII
logos, and there is no realistic way one person can draw them for every distro.

## Add a distro logo

1. **Add the art** to `src/logos.rs`:

   ```rust
   pub const mydistro: Logo = Logo { lines: &[
       "\x1b[38;5;4m      /\\      ",
       "\x1b[38;5;6m     /  \\     ",
       "\x1b[38;5;4m    /    \\    ",
   ] };
   ```

   - Keep every line an array element, including blank lines.
   - Colors are plain ANSI SGR escapes (`\x1b[38;5;Nm` or truecolor
     `\x1b[38;2;R;G;Bm`). End a line with a color escape when the next line
     continues in the same color; minfetch intentionally does not reset between
     logo lines so gradients and multi-colour art work.
   - `--no-color` strips the escapes automatically, so no extra work is needed.
   - Keep art at a reasonable width. The info column starts after the widest
     logo line, so very wide art needs a wide terminal.

2. **Register the distro** in the `LOGO_TABLE` in `src/main.rs`:

   ```rust
   LogoEntry { id: "mydistro", name: "My Distro", art: logos::mydistro },
   ```

   The ID is the `ID=` field from `/etc/os-release` on Linux (check it with
   `grep ^ID= /etc/os-release`), or `macos` / `windows` on those platforms.
   No other detection is needed. The table is also what `--list-logos` prints.
   If the distro also appears under another ID (`manjaro-arm`) or a common
   short name (`alma`), add it to `LOGO_ALIASES` in `src/main.rs` as well.

3. **Test it**:

   ```sh
   cargo run --release -- --logo mydistro
   ./target/release/minfetch --logo mydistro --no-color
   ./target/release/minfetch --test-logos          # every logo, colored
   ./target/release/minfetch --debug --logo mydistro
   ```

   Make sure the columns line up, the art is not cut off, and nothing leaks
   color into the info column. `--test-logos` renders the whole set, so a
   broken logo is easy to spot before opening a pull request.

4. **Credit the source.** Do not submit art you did not create or that is not
   MIT-compatible. If the logo comes from another project, add the project,
   URL and copyright holder to `NOTICE`, and add the distro to the list in
   `README.md`.

## Add a report field

Every row is toggled from the setup screen, so a new field needs two matching
registrations:

1. Add an entry to `ALL_FIELDS` in `src/main.rs`:

   ```rust
   Field { id: "myfield", label: "My field" },
   ```

   `id` is what gets written to the config file; `label` is what the report
   and the setup screen display. Keep the label short (about 10 characters).

2. Add the value in `run`:

   ```rust
   report.add("My field", value);
   ```

   The label must match `ALL_FIELDS` exactly — that is how the saved config
   filters the row.

3. Read the value directly from `/proc` or `/sys`. No subprocesses.

4. Add the row and its source to the table in `README.md`.

5. Run `cargo test`, then `minfetch --setup` and confirm the new toggle turns
   the row on and off.

## Other ways to help

- Add package counting for another package manager (rpm, xbps, nix, ...).
- Improve hardware detection (multi-GPU, ARM, containers).
- Report wrong values on your distro, with the output of `minfetch` and the
  relevant `/proc` or `/sys` file.

## Guidelines

- Keep the philosophy: no subprocesses, no dependencies, and configuration
  only through the optional setup screen.
- Prefer small, focused changes. One distro per pull request is perfect.
- Run `cargo test` before opening a pull request.

By contributing you agree that your changes are licensed under the MIT
License (see `LICENSE`).
