//! minfetch — a tiny, fast system information tool.
//!
//! Philosophy: read /proc and /sys directly, print, exit.
//! No config files, no daemon, no dependencies, no shelling out.

const std = @import("std");
const builtin = @import("builtin");

const version = "1.4.0";

// ── Small helpers ────────────────────────────────────────────────────────────

fn eql(a: []const u8, b: []const u8) bool {
    return std.mem.eql(u8, a, b);
}

fn trim(s: []const u8) []const u8 {
    return std.mem.trim(u8, s, " \t\r\n");
}

/// Read a whole file from /proc or /sys. Returns null on any error.
///
/// procfs reports a size of 0, so this streams instead of trusting stat().
fn readFile(io: std.Io, alloc: std.mem.Allocator, path: []const u8) ?[]u8 {
    var file = std.Io.Dir.cwd().openFile(io, path, .{}) catch return null;
    defer file.close(io);
    var buf: [4096]u8 = undefined;
    var reader = file.readerStreaming(io, &buf);
    return reader.interface.allocRemaining(alloc, .limited(8 << 20)) catch null;
}

/// Read a small file and trim its trailing whitespace.
fn readLine(io: std.Io, alloc: std.mem.Allocator, path: []const u8) ?[]const u8 {
    const data = readFile(io, alloc, path) orelse return null;
    return std.mem.trimEnd(u8, data, " \t\r\n");
}

fn readLineFmt(io: std.Io, alloc: std.mem.Allocator, comptime fmt: []const u8, args: anytype) ?[]const u8 {
    const path = std.fmt.allocPrint(alloc, fmt, args) catch return null;
    return readLine(io, alloc, path);
}

/// Resolve a symlink, returning an allocated copy. Used for /sbin/init,
/// /etc/localtime and GPU driver links.
fn readLinkAlloc(io: std.Io, alloc: std.mem.Allocator, path: []const u8) ?[]const u8 {
    var buf: [4096]u8 = undefined;
    const n = std.Io.Dir.readLinkAbsolute(io, path, &buf) catch return null;
    return alloc.dupe(u8, buf[0..n]) catch null;
}

fn isDir(io: std.Io, path: []const u8) bool {
    var dir = std.Io.Dir.openDirAbsolute(io, path, .{}) catch return false;
    dir.close(io);
    return true;
}

fn countSubdirs(io: std.Io, path: []const u8) ?u64 {
    var dir = std.Io.Dir.openDirAbsolute(io, path, .{ .iterate = true }) catch return null;
    defer dir.close(io);
    var count: u64 = 0;
    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (entry.kind == .directory) count += 1;
    }
    return count;
}

fn countFilesEnding(io: std.Io, path: []const u8, suffix: []const u8) ?u64 {
    var dir = std.Io.Dir.openDirAbsolute(io, path, .{ .iterate = true }) catch return null;
    defer dir.close(io);
    var count: u64 = 0;
    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (entry.kind == .file and std.mem.endsWith(u8, entry.name, suffix)) count += 1;
    }
    return count;
}

fn findField(data: []const u8, comptime key: []const u8) ?[]const u8 {
    var it = std.mem.splitScalar(u8, data, '\n');
    while (it.next()) |line| {
        if (!std.mem.startsWith(u8, line, key ++ "=")) continue;
        var value = std.mem.trim(u8, line[key.len + 1 ..], " \t\r");
        if (value.len >= 2 and value[0] == '"' and value[value.len - 1] == '"') {
            value = value[1 .. value.len - 1];
        }
        return value;
    }
    return null;
}

fn humanSize(buf: []u8, bytes: u64) []const u8 {
    const units = [_]struct { name: []const u8, size: u64 }{
        .{ .name = "GiB", .size = 1 << 30 },
        .{ .name = "MiB", .size = 1 << 20 },
        .{ .name = "KiB", .size = 1 << 10 },
    };
    for (units) |u| {
        if (bytes < u.size) continue;
        const whole = bytes / u.size;
        const tenths = (bytes % u.size) * 10 / u.size;
        if (tenths == 0)
            return std.fmt.bufPrint(buf, "{d} {s}", .{ whole, u.name }) catch "?";
        return std.fmt.bufPrint(buf, "{d}.{d} {s}", .{ whole, tenths, u.name }) catch "?";
    }
    return std.fmt.bufPrint(buf, "{d} B", .{bytes}) catch "?";
}

fn percent(used: u64, total: u64) u64 {
    if (total == 0) return 0;
    return used * 100 / total;
}

fn formatUptime(buf: []u8, secs: u64) []const u8 {
    const days = secs / 86_400;
    const hours = secs % 86_400 / 3_600;
    const mins = secs % 3_600 / 60;
    if (days > 0)
        return std.fmt.bufPrint(buf, "{d}d {d}h {d}m", .{ days, hours, mins }) catch "?";
    if (hours > 0)
        return std.fmt.bufPrint(buf, "{d}h {d}m", .{ hours, mins }) catch "?";
    if (mins > 0)
        return std.fmt.bufPrint(buf, "{d}m", .{mins}) catch "?";
    return "<1m";
}

fn formatGhz(buf: []u8, khz: u64) []const u8 {
    const hundredths = khz / 10_000;
    return std.fmt.bufPrint(buf, "{d}.{d:0>2}", .{ hundredths / 100, hundredths % 100 }) catch "?";
}

// ── Output ───────────────────────────────────────────────────────────────────

const Palette = struct {
    /// Escape sequence that starts the accent style, e.g. "\x1b[1;36m".
    accent: ?[]const u8,

    fn reset(self: Palette) []const u8 {
        return if (self.accent != null) "\x1b[0m" else "";
    }
};

fn makeAccent(alloc: std.mem.Allocator, raw: []const u8) ![]const u8 {
    var color = trim(raw);
    // Some distros write "0;34"; the leading reset would cancel our bold.
    if (std.mem.startsWith(u8, color, "0;")) color = color[2..];
    for (color) |c| {
        if (!std.ascii.isDigit(c) and c != ';') color = "36";
    }
    if (color.len == 0) color = "36";
    if (std.mem.startsWith(u8, color, "1;"))
        return std.fmt.allocPrint(alloc, "\x1b[{s}m", .{color});
    return std.fmt.allocPrint(alloc, "\x1b[1;{s}m", .{color});
}

const Line = struct {
    key: []const u8,
    value: []const u8,
};

const Report = struct {
    lines: [32]Line = undefined,
    len: usize = 0,

    fn add(self: *Report, key: []const u8, value: []const u8) void {
        if (self.len >= self.lines.len) return;
        self.lines[self.len] = .{ .key = key, .value = value };
        self.len += 1;
    }
};

// ── Configuration ────────────────────────────────────────────────────────────
// minfetch runs without a config file. On the first interactive run it offers
// a setup screen and saves the choices; `--setup` reopens it at any time.

const Field = struct {
    /// Lowercase name used in the config file.
    id: []const u8,
    /// Label used by the report and the setup screen.
    label: []const u8,
};

const all_fields = [_]Field{
    .{ .id = "os", .label = "OS" },
    .{ .id = "host", .label = "Host" },
    .{ .id = "board", .label = "Board" },
    .{ .id = "bios", .label = "BIOS" },
    .{ .id = "kernel", .label = "Kernel" },
    .{ .id = "init", .label = "Init" },
    .{ .id = "uptime", .label = "Uptime" },
    .{ .id = "load", .label = "Load" },
    .{ .id = "processes", .label = "Processes" },
    .{ .id = "packages", .label = "Packages" },
    .{ .id = "shell", .label = "Shell" },
    .{ .id = "desktop", .label = "Desktop" },
    .{ .id = "session", .label = "Session" },
    .{ .id = "terminal", .label = "Terminal" },
    .{ .id = "locale", .label = "Locale" },
    .{ .id = "timezone", .label = "Timezone" },
    .{ .id = "display", .label = "Display" },
    .{ .id = "cpu", .label = "CPU" },
    .{ .id = "cache", .label = "Cache" },
    .{ .id = "gpu", .label = "GPU" },
    .{ .id = "memory", .label = "Memory" },
    .{ .id = "swap", .label = "Swap" },
    .{ .id = "disk", .label = "Disk" },
    .{ .id = "network", .label = "Network" },
    .{ .id = "battery", .label = "Battery" },
    .{ .id = "temp", .label = "Temp" },
};

const Config = struct {
    enabled: [all_fields.len]bool,
    logo: bool = true,
    color: bool = true,

    fn defaults() Config {
        var config: Config = .{ .enabled = undefined };
        for (&config.enabled) |*enabled| enabled.* = true;
        return config;
    }
};

fn fieldIndexById(id: []const u8) ?usize {
    for (all_fields, 0..) |field, i| {
        if (eql(field.id, id)) return i;
    }
    return null;
}

fn fieldEnabled(config: *const Config, label: []const u8) bool {
    for (all_fields, 0..) |field, i| {
        if (eql(field.label, label)) return config.enabled[i];
    }
    return true;
}

fn parseBool(value: []const u8) ?bool {
    if (eql(value, "true") or eql(value, "1") or eql(value, "yes") or eql(value, "on")) return true;
    if (eql(value, "false") or eql(value, "0") or eql(value, "no") or eql(value, "off")) return false;
    return null;
}

fn configPath(alloc: std.mem.Allocator, init: std.process.Init) ?[]const u8 {
    if (envValue(init, "MINFETCH_CONFIG")) |path| return path;
    if (envValue(init, "XDG_CONFIG_HOME")) |base| {
        return std.fmt.allocPrint(alloc, "{s}/minfetch/config", .{base}) catch null;
    }
    if (envValue(init, "HOME")) |home| {
        return std.fmt.allocPrint(alloc, "{s}/.config/minfetch/config", .{home}) catch null;
    }
    return null;
}

fn loadConfig(io: std.Io, alloc: std.mem.Allocator, path: []const u8) ?Config {
    const data = readFile(io, alloc, path) orelse return null;
    var config = Config.defaults();

    var lines = std.mem.splitScalar(u8, data, '\n');
    while (lines.next()) |raw_line| {
        const line = trim(raw_line);
        if (line.len == 0 or line[0] == '#') continue;
        const equals = std.mem.indexOfScalar(u8, line, '=') orelse continue;
        const key = trim(line[0..equals]);
        const value = trim(line[equals + 1 ..]);

        if (eql(key, "logo")) {
            if (parseBool(value)) |enabled| config.logo = enabled;
        } else if (eql(key, "color")) {
            if (parseBool(value)) |enabled| config.color = enabled;
        } else if (eql(key, "fields")) {
            for (&config.enabled) |*enabled| enabled.* = false;
            var ids = std.mem.tokenizeAny(u8, value, ", \t");
            while (ids.next()) |id| {
                if (fieldIndexById(id)) |index| config.enabled[index] = true;
            }
        }
    }
    return config;
}

fn saveConfig(io: std.Io, path: []const u8, config: *const Config) !void {
    if (std.fs.path.dirname(path)) |dir| {
        std.Io.Dir.createDirAbsolute(io, dir, .default_dir) catch {};
    }

    var buf: [4096]u8 = undefined;
    var text = std.Io.Writer.fixed(&buf);
    try text.writeAll("# minfetch configuration\n");
    try text.writeAll("# Reopen this screen with: minfetch --setup\n\n");
    try text.print("logo = {s}\n", .{if (config.logo) "true" else "false"});
    try text.print("color = {s}\n", .{if (config.color) "true" else "false"});
    try text.writeAll("fields = ");
    var first = true;
    for (all_fields, 0..) |field, i| {
        if (!config.enabled[i]) continue;
        if (!first) try text.writeAll(",");
        try text.writeAll(field.id);
        first = false;
    }
    try text.writeAll("\n");

    var file = try std.Io.Dir.createFileAbsolute(io, path, .{});
    defer file.close(io);
    try file.writeStreamingAll(io, text.buffered());
}

// ── Logos ────────────────────────────────────────────────────────────────────
// Full-size, colored distro art lives in logos.zig. Add new distros there.

const logos = @import("logos.zig");
const Logo = logos.Logo;

/// Every selectable logo. `id` is the `/etc/os-release` ID (plus the "tux"
/// fallback), so `--logo <id>` accepts exactly what this table lists.
const LogoEntry = struct {
    id: []const u8,
    name: []const u8,
    art: Logo,
};

const logo_table = [_]LogoEntry{
    .{ .id = "arch", .name = "Arch Linux", .art = logos.arch },
    .{ .id = "cachyos", .name = "CachyOS", .art = logos.cachyos },
    .{ .id = "chimera", .name = "Chimera Linux", .art = logos.chimera },
    .{ .id = "debian", .name = "Debian", .art = logos.debian },
    .{ .id = "fedora", .name = "Fedora", .art = logos.fedora },
    .{ .id = "garuda", .name = "Garuda Linux", .art = logos.garuda },
    .{ .id = "gentoo", .name = "Gentoo", .art = logos.gentoo },
    .{ .id = "linuxmint", .name = "Linux Mint", .art = logos.linuxmint },
    .{ .id = "mx", .name = "MX Linux", .art = logos.mx },
    .{ .id = "nixos", .name = "NixOS", .art = logos.nixos },
    .{ .id = "pop", .name = "Pop!_OS", .art = logos.pop },
    .{ .id = "ubuntu", .name = "Ubuntu", .art = logos.ubuntu },
    .{ .id = "void", .name = "Void Linux", .art = logos.voidlinux },
    .{ .id = "tux", .name = "Linux (fallback)", .art = logos.tux },
};

fn findLogo(id: []const u8) ?LogoEntry {
    for (logo_table) |entry| {
        if (eql(entry.id, id)) return entry;
    }
    return null;
}

fn selectLogo(id: []const u8) Logo {
    return if (findLogo(id)) |entry| entry.art else logos.tux;
}

/// The table ID that will be used for an os-release ID, for --debug.
fn resolveLogoId(id: []const u8) []const u8 {
    return if (findLogo(id) != null) id else "tux";
}

/// Length of a logo line in terminal cells, ignoring ANSI escapes.
fn visibleLen(line: []const u8) usize {
    var i: usize = 0;
    var cells: usize = 0;
    while (i < line.len) {
        if (line[i] == 0x1b and i + 1 < line.len and line[i + 1] == '[') {
            i += 2;
            while (i < line.len and !(line[i] >= 0x40 and line[i] <= 0x7e)) i += 1;
            if (i < line.len) i += 1;
            continue;
        }
        if ((line[i] & 0xc0) != 0x80) cells += 1;
        i += 1;
    }
    return cells;
}

fn logoWidth(logo: Logo) usize {
    var width: usize = 0;
    for (logo.lines) |line| width = @max(width, visibleLen(line));
    return width;
}

/// Write a logo line, keeping its own colors or stripping them.
fn writeLogoLine(w: *std.Io.Writer, line: []const u8, colors_on: bool) !void {
    if (colors_on) {
        try w.writeAll(line);
        return;
    }
    var i: usize = 0;
    while (i < line.len) {
        if (line[i] == 0x1b and i + 1 < line.len and line[i + 1] == '[') {
            i += 2;
            while (i < line.len and !(line[i] >= 0x40 and line[i] <= 0x7e)) i += 1;
            if (i < line.len) i += 1;
            continue;
        }
        const start = i;
        while (i < line.len and line[i] != 0x1b) i += 1;
        try w.writeAll(line[start..i]);
    }
}

// ── System data ──────────────────────────────────────────────────────────────

const OsInfo = struct {
    id: []const u8 = "",
    pretty: []const u8 = "Linux",
    ansi: []const u8 = "36",
};

fn readOsInfo(io: std.Io, alloc: std.mem.Allocator) OsInfo {
    const data = readFile(io, alloc, "/etc/os-release") orelse
        readFile(io, alloc, "/usr/lib/os-release") orelse return .{};
    return .{
        .id = findField(data, "ID") orelse "",
        .pretty = findField(data, "PRETTY_NAME") orelse "Linux",
        .ansi = findField(data, "ANSI_COLOR") orelse "36",
    };
}

const CpuInfo = struct {
    model: []const u8 = "Unknown CPU",
    threads: u64 = 0,
    physical: u64 = 0,
    max_khz: u64 = 0,
    min_khz: u64 = 0,
    governor: ?[]const u8 = null,
};

fn cpuField(line: []const u8, key: []const u8) ?[]const u8 {
    if (!std.mem.startsWith(u8, line, key)) return null;
    const colon = std.mem.indexOfScalar(u8, line, ':') orelse return null;
    return std.mem.trim(u8, line[colon + 1 ..], " \t");
}

fn readCpuInfo(io: std.Io, alloc: std.mem.Allocator) CpuInfo {
    var info = CpuInfo{};
    const data = readFile(io, alloc, "/proc/cpuinfo") orelse return info;

    var sockets: [16]u32 = undefined;
    var socket_count: usize = 0;
    var cores_per_socket: u64 = 0;

    var it = std.mem.splitScalar(u8, data, '\n');
    while (it.next()) |line| {
        if (std.mem.startsWith(u8, line, "processor")) info.threads += 1;
        if (cpuField(line, "model name")) |model| info.model = model;
        if (cpuField(line, "cpu cores")) |cores| {
            cores_per_socket = std.fmt.parseInt(u64, cores, 10) catch cores_per_socket;
        }
        if (cpuField(line, "physical id")) |id| {
            const socket = std.fmt.parseInt(u32, id, 10) catch continue;
            var seen = false;
            for (sockets[0..socket_count]) |known| {
                if (known == socket) seen = true;
            }
            if (!seen and socket_count < sockets.len) {
                sockets[socket_count] = socket;
                socket_count += 1;
            }
        }
    }

    const sockets_n: u64 = if (socket_count > 0) socket_count else 1;
    if (cores_per_socket > 0) {
        info.physical = @min(cores_per_socket * sockets_n, info.threads);
    } else {
        info.physical = info.threads;
    }

    if (readLine(io, alloc, "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")) |freq| {
        info.max_khz = std.fmt.parseInt(u64, trim(freq), 10) catch 0;
    }
    if (readLine(io, alloc, "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_min_freq")) |freq| {
        info.min_khz = std.fmt.parseInt(u64, trim(freq), 10) catch 0;
    }
    info.governor = readLine(io, alloc, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor");

    // "Intel(R) Core(TM) i5-8500 CPU @ 3.00GHz" -> "Intel(R) Core(TM) i5-8500"
    // The advertised base clock is redundant next to the real max clock.
    if (std.mem.indexOf(u8, info.model, " @ ")) |at| {
        info.model = std.mem.trimEnd(u8, info.model[0..at], " ");
    }
    if (std.mem.endsWith(u8, info.model, " CPU")) {
        info.model = info.model[0 .. info.model.len - 4];
    }
    return info;
}

fn parseCacheSize(s: []const u8) ?u64 {
    var value = trim(s);
    if (value.len == 0) return null;
    var multiplier: u64 = 1;
    switch (value[value.len - 1]) {
        'K' => {
            multiplier = 1 << 10;
            value = value[0 .. value.len - 1];
        },
        'M' => {
            multiplier = 1 << 20;
            value = value[0 .. value.len - 1];
        },
        'G' => {
            multiplier = 1 << 30;
            value = value[0 .. value.len - 1];
        },
        else => {},
    }
    const count = std.fmt.parseInt(u64, value, 10) catch return null;
    return count * multiplier;
}

/// Cache sizes of CPU 0, e.g. "L1d 32 KiB · L1i 32 KiB · L2 256 KiB · L3 9 MiB".
fn readCaches(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    var parts: [8][]const u8 = undefined;
    var n: usize = 0;

    var index: usize = 0;
    while (index < 12 and n < parts.len) : (index += 1) {
        const base = std.fmt.allocPrint(alloc, "/sys/devices/system/cpu/cpu0/cache/index{d}", .{index}) catch continue;
        const level = readLineFmt(io, alloc, "{s}/level", .{base}) orelse continue;
        const kind = readLineFmt(io, alloc, "{s}/type", .{base}) orelse continue;
        const size = readLineFmt(io, alloc, "{s}/size", .{base}) orelse continue;
        const bytes = parseCacheSize(size) orelse continue;
        var size_buf: [32]u8 = undefined;
        const suffix = if (eql(kind, "Instruction")) "i" else if (eql(kind, "Data")) "d" else "";
        parts[n] = std.fmt.allocPrint(alloc, "L{s}{s} {s}", .{
            level, suffix, humanSize(&size_buf, bytes),
        }) catch continue;
        n += 1;
    }
    if (n == 0) return null;
    return std.mem.join(alloc, " \u{00b7} ", parts[0..n]) catch null;
}

const MemInfo = struct {
    total: u64 = 0,
    available: u64 = 0,
    swap_total: u64 = 0,
    swap_free: u64 = 0,
};

fn memValue(data: []const u8, comptime key: []const u8) ?u64 {
    var it = std.mem.splitScalar(u8, data, '\n');
    while (it.next()) |line| {
        if (!std.mem.startsWith(u8, line, key ++ ":")) continue;
        const rest = trim(line[key.len + 1 ..]);
        const end = std.mem.indexOfScalar(u8, rest, ' ') orelse rest.len;
        return std.fmt.parseInt(u64, rest[0..end], 10) catch null;
    }
    return null;
}

fn readMemInfo(io: std.Io, alloc: std.mem.Allocator) ?MemInfo {
    const data = readFile(io, alloc, "/proc/meminfo") orelse return null;
    var info = MemInfo{
        .total = (memValue(data, "MemTotal") orelse return null) * 1024,
        .available = (memValue(data, "MemAvailable") orelse 0) * 1024,
        .swap_total = (memValue(data, "SwapTotal") orelse 0) * 1024,
        .swap_free = (memValue(data, "SwapFree") orelse 0) * 1024,
    };
    if (info.available > info.total) info.available = info.total;
    return info;
}

const PciNames = struct {
    vendor: ?[]const u8 = null,
    device: ?[]const u8 = null,
};

fn parseHexId(s: []const u8) ?u16 {
    var v = trim(s);
    if (std.mem.startsWith(u8, v, "0x")) v = v[2..];
    if (v.len < 4) return null;
    return std.fmt.parseInt(u16, v[0..4], 16) catch null;
}

fn lookupPci(ids: []const u8, vendor: u16, device: u16) PciNames {
    var result = PciNames{};
    var in_vendor = false;
    var it = std.mem.splitScalar(u8, ids, '\n');
    while (it.next()) |line| {
        if (line.len == 0 or line[0] == '#') continue;
        if (line[0] == '\t') {
            if (!in_vendor or line.len < 7) continue;
            const id = parseHexId(line[1..5]) orelse continue;
            if (id != device) continue;
            result.device = trim(line[5..]);
            break;
        }
        if (in_vendor) break;
        if (line.len < 7) continue;
        if (parseHexId(line[0..4])) |id| {
            if (id != vendor) continue;
            in_vendor = true;
            result.vendor = trim(line[5..]);
        }
    }
    return result;
}

fn fallbackVendor(id: u16) ?[]const u8 {
    return switch (id) {
        0x10de => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        0x1af4 => "Red Hat",
        0x1b36 => "Red Hat",
        0x15ad => "VMware",
        0x1234 => "QEMU",
        0x1414 => "Microsoft",
        else => null,
    };
}

fn readGpuNames(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    var dir = std.Io.Dir.openDirAbsolute(io, "/sys/class/drm", .{ .iterate = true }) catch return null;
    defer dir.close(io);

    var ids_data: ?[]u8 = null;
    const ids_paths = [_][]const u8{
        "/usr/share/hwdata/pci.ids",
        "/usr/share/misc/pci.ids",
        "/usr/share/pci.ids",
    };
    for (ids_paths) |path| {
        ids_data = readFile(io, alloc, path);
        if (ids_data != null) break;
    }

    var names: [8][]const u8 = undefined;
    var count: usize = 0;

    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (!std.mem.startsWith(u8, entry.name, "card")) continue;
        if (entry.name.len < 5 or !std.ascii.isDigit(entry.name[4])) continue;
        if (std.mem.indexOfScalar(u8, entry.name, '-') != null) continue;
        if (count >= names.len) break;

        const vendor_path = std.fmt.allocPrint(alloc, "/sys/class/drm/{s}/device/vendor", .{entry.name}) catch continue;
        const device_path = std.fmt.allocPrint(alloc, "/sys/class/drm/{s}/device/device", .{entry.name}) catch continue;
        const vendor = parseHexId(readLine(io, alloc, vendor_path) orelse continue) orelse continue;
        const device = parseHexId(readLine(io, alloc, device_path) orelse continue) orelse continue;

        const pci = if (ids_data) |ids| lookupPci(ids, vendor, device) else PciNames{};
        const vendor_name = pci.vendor orelse fallbackVendor(vendor);

        var name: []const u8 = undefined;
        if (pci.device) |dev_name| {
            if (vendor_name) |ven_name| {
                if (!std.mem.startsWith(u8, dev_name, ven_name))
                    name = std.fmt.allocPrint(alloc, "{s} {s}", .{ ven_name, dev_name }) catch dev_name
                else
                    name = dev_name;
            } else name = dev_name;
        } else if (vendor_name) |ven_name| {
            name = std.fmt.allocPrint(alloc, "{s} Device {X:0>4}", .{ ven_name, device }) catch "GPU";
        } else {
            name = std.fmt.allocPrint(alloc, "GPU {X:0>4}:{X:0>4}", .{ vendor, device }) catch "GPU";
        }

        if (std.fmt.allocPrint(alloc, "/sys/class/drm/{s}/device/driver", .{entry.name}) catch null) |driver_path| {
            if (readLinkAlloc(io, alloc, driver_path)) |target| {
                const driver = std.fs.path.basename(target);
                if (driver.len > 0)
                    name = std.fmt.allocPrint(alloc, "{s} [{s}]", .{ name, driver }) catch name;
            }
        }

        names[count] = name;
        count += 1;
    }

    if (count == 0) return null;
    return std.mem.join(alloc, ", ", names[0..count]) catch names[0];
}

fn readDisplay(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    var dir = std.Io.Dir.openDirAbsolute(io, "/sys/class/drm", .{ .iterate = true }) catch return null;
    defer dir.close(io);

    var parts: [4][]const u8 = undefined;
    var count: usize = 0;

    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (count >= parts.len) break;
        const dash = std.mem.indexOfScalar(u8, entry.name, '-') orelse continue;
        const connector = entry.name[dash + 1 ..];
        if (connector.len == 0) continue;

        const modes = readFile(io, alloc, std.fmt.allocPrint(alloc, "/sys/class/drm/{s}/modes", .{entry.name}) catch continue) orelse continue;
        const mode = trim(std.mem.sliceTo(modes, '\n'));
        if (mode.len == 0) continue;

        parts[count] = std.fmt.allocPrint(alloc, "{s} ({s})", .{ mode, connector }) catch mode;
        count += 1;
    }
    if (count == 0) return null;
    return std.mem.join(alloc, ", ", parts[0..count]) catch parts[0];
}

fn countLines(data: []const u8, prefix: []const u8) u64 {
    var count: u64 = 0;
    var it = std.mem.splitScalar(u8, data, '\n');
    while (it.next()) |line| {
        if (std.mem.startsWith(u8, line, prefix)) count += 1;
    }
    return count;
}

fn pushPackage(
    alloc: std.mem.Allocator,
    parts: *[6][]const u8,
    n: *usize,
    count: u64,
    manager: []const u8,
) void {
    if (count == 0 or n.* >= parts.len) return;
    parts[n.*] = std.fmt.allocPrint(alloc, "{d} ({s})", .{ count, manager }) catch return;
    n.* += 1;
}

fn readPackages(io: std.Io, alloc: std.mem.Allocator, init: std.process.Init) ?[]const u8 {
    var parts: [6][]const u8 = undefined;
    var n: usize = 0;

    if (countSubdirs(io, "/var/lib/pacman/local")) |count| {
        pushPackage(alloc, &parts, &n, count, "pacman");
    } else if (readFile(io, alloc, "/var/lib/dpkg/status")) |data| {
        pushPackage(alloc, &parts, &n, countLines(data, "Package:"), "dpkg");
    } else if (readFile(io, alloc, "/lib/apk/db/installed")) |data| {
        pushPackage(alloc, &parts, &n, countLines(data, "P:"), "apk");
    }

    var flatpak: u64 = 0;
    if (countSubdirs(io, "/var/lib/flatpak/app")) |count| flatpak += count;
    if (envValue(init, "HOME")) |home| {
        if (countSubdirs(io, std.fmt.allocPrint(alloc, "{s}/.local/share/flatpak/app", .{home}) catch "")) |count| {
            flatpak += count;
        }
    }
    pushPackage(alloc, &parts, &n, flatpak, "flatpak");

    if (countFilesEnding(io, "/var/lib/snapd/snaps", ".snap")) |count| {
        pushPackage(alloc, &parts, &n, count, "snap");
    }

    if (n == 0) return null;
    return std.mem.join(alloc, ", ", parts[0..n]) catch null;
}

const DiskUsage = struct {
    used: u64,
    free: u64,
    total: u64,
};

/// Linux statfs(2). Only valid where the userspace long is 64 bits.
const StatFs = extern struct {
    f_type: i64,
    f_bsize: i64,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_fsid: [2]i32,
    f_namelen: i64,
    f_frsize: i64,
    f_flags: i64,
    f_spare: [4]i64,
};

fn readDiskUsage(path: [:0]const u8) ?DiskUsage {
    if (comptime builtin.os.tag != .linux) return null;
    if (comptime @bitSizeOf(usize) != 64) return null;

    var st: StatFs = undefined;
    const rc = std.os.linux.syscall2(.statfs, @intFromPtr(path.ptr), @intFromPtr(&st));
    if (std.os.linux.errno(rc) != .SUCCESS) return null;

    const frsize: u64 = if (st.f_frsize > 0) @intCast(st.f_frsize) else @intCast(st.f_bsize);
    return .{
        .used = (st.f_blocks - st.f_bfree) * frsize,
        .free = st.f_bavail * frsize,
        .total = st.f_blocks * frsize,
    };
}

/// Filesystem type of a mount point, from /proc/mounts.
fn readFsType(io: std.Io, alloc: std.mem.Allocator, mountpoint: []const u8) ?[]const u8 {
    const data = readFile(io, alloc, "/proc/mounts") orelse return null;
    var lines = std.mem.splitScalar(u8, data, '\n');
    while (lines.next()) |line| {
        var fields = std.mem.tokenizeScalar(u8, line, ' ');
        _ = fields.next() orelse continue; // device
        const mount = fields.next() orelse continue;
        if (!eql(mount, mountpoint)) continue;
        return fields.next();
    }
    return null;
}

// ── Extra detail readers ────────────────────────────────────────────────────

fn readDmi(io: std.Io, alloc: std.mem.Allocator, comptime field: []const u8) ?[]const u8 {
    return readLineFmt(io, alloc, "/sys/devices/virtual/dmi/id/{s}", .{field});
}

/// "ASUSTeK COMPUTER INC." + "PRIME H310M-R R2.0", without repeating a prefix.
fn combineNames(alloc: std.mem.Allocator, first: ?[]const u8, second: ?[]const u8) ?[]const u8 {
    const name = second orelse return first;
    if (first) |prefix| {
        if (prefix.len == 0 or std.mem.startsWith(u8, name, prefix)) return name;
        return std.fmt.allocPrint(alloc, "{s} {s}", .{ prefix, name }) catch name;
    }
    return name;
}

fn readInit(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    const link_paths = [_][]const u8{ "/sbin/init", "/usr/sbin/init" };
    for (link_paths) |path| {
        if (readLinkAlloc(io, alloc, path)) |target| {
            const base = std.fs.path.basename(target);
            if (base.len > 0 and !eql(base, "init") and !eql(base, "busybox")) return base;
        }
    }

    const checks = [_]struct { path: []const u8, name: []const u8 }{
        .{ .path = "/run/systemd/system", .name = "systemd" },
        .{ .path = "/run/openrc", .name = "OpenRC" },
        .{ .path = "/run/runit", .name = "runit" },
        .{ .path = "/run/dinit", .name = "dinit" },
        .{ .path = "/run/s6-rc", .name = "s6" },
        .{ .path = "/run/service", .name = "s6" },
    };
    for (checks) |check| {
        if (isDir(io, check.path)) return check.name;
    }
    return null;
}

fn readLoad(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    const data = readLine(io, alloc, "/proc/loadavg") orelse return null;
    var parts: [3][]const u8 = undefined;
    var n: usize = 0;
    var it = std.mem.tokenizeAny(u8, data, " \t");
    while (it.next()) |token| {
        if (n >= parts.len) break;
        parts[n] = token;
        n += 1;
    }
    if (n < parts.len) return null;
    return std.mem.join(alloc, " ", parts[0..]) catch null;
}

fn countProcesses(io: std.Io) ?u64 {
    var dir = std.Io.Dir.openDirAbsolute(io, "/proc", .{ .iterate = true }) catch return null;
    defer dir.close(io);
    var count: u64 = 0;
    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (entry.name.len == 0) continue;
        var numeric = true;
        for (entry.name) |c| {
            if (!std.ascii.isDigit(c)) {
                numeric = false;
                break;
            }
        }
        if (numeric) count += 1;
    }
    return count;
}

fn readTimezone(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    if (readLinkAlloc(io, alloc, "/etc/localtime")) |target| {
        const prefixes = [_][]const u8{
            "/usr/share/zoneinfo/",
            "../usr/share/zoneinfo/",
            "/usr/lib/zoneinfo/",
        };
        for (prefixes) |prefix| {
            if (std.mem.startsWith(u8, target, prefix)) return target[prefix.len..];
        }
    }
    return readLine(io, alloc, "/etc/timezone");
}

const SockaddrIn = extern struct {
    family: u16,
    port: u16,
    addr: u32,
    zero: [8]u8,
};

const IfReq = extern struct {
    name: [16]u8,
    sockaddr: SockaddrIn,
    pad: [8]u8,
};

fn ifaceIpv4(fd: i32, name: []const u8) ?[4]u8 {
    if (name.len >= 16) return null;
    var ifr: IfReq = std.mem.zeroes(IfReq);
    @memcpy(ifr.name[0..name.len], name);
    const rc = std.os.linux.ioctl(fd, std.os.linux.SIOCGIFADDR, @intFromPtr(&ifr));
    if (std.os.linux.errno(rc) != .SUCCESS) return null;
    const octets = std.mem.asBytes(&ifr.sockaddr.addr);
    return .{ octets[0], octets[1], octets[2], octets[3] };
}

fn readNetwork(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    if (comptime builtin.os.tag != .linux) return null;

    const raw_fd = std.os.linux.socket(std.os.linux.AF.INET, std.os.linux.SOCK.DGRAM, 0);
    if (std.os.linux.errno(raw_fd) != .SUCCESS) return null;
    const fd: i32 = @intCast(raw_fd);
    defer _ = std.os.linux.close(fd);

    var dir = std.Io.Dir.openDirAbsolute(io, "/sys/class/net", .{ .iterate = true }) catch return null;
    defer dir.close(io);

    var parts: [8][]const u8 = undefined;
    var n: usize = 0;

    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (n >= parts.len) break;
        if (eql(entry.name, "lo")) continue;

        const state = readLineFmt(io, alloc, "/sys/class/net/{s}/operstate", .{entry.name}) orelse "unknown";
        if (eql(state, "down")) continue;

        const octets = ifaceIpv4(fd, entry.name) orelse continue;
        parts[n] = std.fmt.allocPrint(alloc, "{s} {d}.{d}.{d}.{d}", .{
            entry.name, octets[0], octets[1], octets[2], octets[3],
        }) catch continue;
        n += 1;
    }
    if (n == 0) return null;
    return std.mem.join(alloc, ", ", parts[0..n]) catch null;
}

fn readBattery(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    var dir = std.Io.Dir.openDirAbsolute(io, "/sys/class/power_supply", .{ .iterate = true }) catch return null;
    defer dir.close(io);

    var parts: [4][]const u8 = undefined;
    var n: usize = 0;

    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (n >= parts.len) break;
        const base = std.fmt.allocPrint(alloc, "/sys/class/power_supply/{s}", .{entry.name}) catch continue;
        const kind = readLineFmt(io, alloc, "{s}/type", .{base}) orelse continue;
        if (!eql(kind, "Battery")) continue;

        const capacity = readLineFmt(io, alloc, "{s}/capacity", .{base});
        const status = readLineFmt(io, alloc, "{s}/status", .{base});

        if (capacity) |percent_left| {
            parts[n] = if (status) |battery_status|
                std.fmt.allocPrint(alloc, "{s}% ({s})", .{ percent_left, battery_status }) catch continue
            else
                std.fmt.allocPrint(alloc, "{s}%", .{percent_left}) catch continue;
        } else if (status) |battery_status| {
            parts[n] = battery_status;
        } else continue;
        n += 1;
    }
    if (n == 0) return null;
    return std.mem.join(alloc, ", ", parts[0..n]) catch null;
}

fn isCpuTempChip(name: []const u8) bool {
    const names = [_][]const u8{
        "coretemp", "k10temp", "zenpower", "cpu_thermal", "soc_thermal", "cpu",
    };
    for (names) |candidate| {
        if (eql(name, candidate)) return true;
    }
    return false;
}

fn readTemperature(io: std.Io, alloc: std.mem.Allocator) ?[]const u8 {
    var dir = std.Io.Dir.openDirAbsolute(io, "/sys/class/hwmon", .{ .iterate = true }) catch return null;
    defer dir.close(io);

    var preferred: ?[]const u8 = null;
    var fallback: ?[]const u8 = null;

    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        const base = std.fmt.allocPrint(alloc, "/sys/class/hwmon/{s}", .{entry.name}) catch continue;
        const chip = readLineFmt(io, alloc, "{s}/name", .{base}) orelse continue;

        var max_milli: i64 = 0;
        var index: usize = 1;
        while (index <= 16) : (index += 1) {
            const raw = readLineFmt(io, alloc, "{s}/temp{d}_input", .{ base, index }) orelse continue;
            const milli = std.fmt.parseInt(i64, trim(raw), 10) catch continue;
            if (milli > max_milli) max_milli = milli;
        }
        if (max_milli == 0) continue;

        const value = std.fmt.allocPrint(alloc, "{d} \u{00b0}C ({s})", .{
            @divTrunc(max_milli, 1000), chip,
        }) catch continue;

        if (isCpuTempChip(chip)) {
            preferred = value;
            break;
        }
        if (fallback == null) fallback = value;
    }
    return preferred orelse fallback;
}

fn envValue(init: std.process.Init, key: []const u8) ?[]const u8 {
    const value = init.environ_map.get(key) orelse return null;
    if (value.len == 0) return null;
    return value;
}

fn isShell(name: []const u8) bool {
    const shells = [_][]const u8{
        "sh",   "bash", "zsh",    "fish",   "dash",  "ksh",  "mksh",
        "tcsh", "csh",  "nu",     "elvish", "xonsh", "yash", "ash",
        "sudo", "doas", "pkexec", "init",   "login",
    };
    for (shells) |shell| if (eql(name, shell)) return true;
    return false;
}

/// Walk up the process tree looking for the terminal emulator.
fn detectTerminal(io: std.Io, alloc: std.mem.Allocator, init: std.process.Init) ?[]const u8 {
    if (envValue(init, "TERM_PROGRAM")) |program| return program;

    var pid: []const u8 = "self";
    var hops: usize = 0;
    while (hops < 8) : (hops += 1) {
        const stat_path = std.fmt.allocPrint(alloc, "/proc/{s}/stat", .{pid}) catch return null;
        const stat = readLine(io, alloc, stat_path) orelse return null;
        const close = std.mem.lastIndexOfScalar(u8, stat, ')') orelse return null;
        var fields = std.mem.tokenizeScalar(u8, stat[close + 1 ..], ' ');
        _ = fields.next(); // process state
        const ppid = fields.next() orelse return null;

        const comm_path = std.fmt.allocPrint(alloc, "/proc/{s}/comm", .{ppid}) catch return null;
        const comm = readLine(io, alloc, comm_path) orelse return null;
        if (comm.len == 0 or eql(comm, "systemd") or eql(comm, "minfetch") or isShell(comm)) {
            pid = ppid;
            continue;
        }
        return comm;
    }
    return null;
}

// ── Render ───────────────────────────────────────────────────────────────────

fn render(
    io: std.Io,
    alloc: std.mem.Allocator,
    init: std.process.Init,
    report: *const Report,
    logo: Logo,
    palette: Palette,
    config: *const Config,
) !void {
    var out_buf: [8192]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &out_buf);
    const w = &fw.interface;

    const title = std.fmt.allocPrint(alloc, "{s}@{s}", .{
        envValue(init, "USER") orelse envValue(init, "LOGNAME") orelse "user",
        readLine(io, alloc, "/proc/sys/kernel/hostname") orelse "localhost",
    }) catch "user@localhost";

    var visible: [32]Line = undefined;
    var visible_len: usize = 0;
    for (report.lines[0..report.len]) |line| {
        if (!fieldEnabled(config, line.key)) continue;
        visible[visible_len] = line;
        visible_len += 1;
    }

    var key_width: usize = 0;
    for (visible[0..visible_len]) |line| key_width = @max(key_width, line.key.len);

    const logo_width = logoWidth(logo);
    const rows = @max(logo.lines.len, visible_len + 2);
    const accent = palette.accent orelse "";
    const reset = palette.reset();

    for (0..rows) |i| {
        // Left column: logo, padded to a common width.
        if (logo.lines.len != 0) {
            if (i < logo.lines.len) {
                const line = logo.lines[i];
                try writeLogoLine(w, line, palette.accent != null);
                var pad = logo_width - visibleLen(line);
                while (pad > 0) : (pad -= 1) try w.writeAll(" ");
            } else {
                var pad = logo_width;
                while (pad > 0) : (pad -= 1) try w.writeAll(" ");
            }
            try w.writeAll("   ");
        }

        // Right column: title, separator, then one key/value line.
        if (i == 0) {
            try w.print("{s}{s}{s}\n", .{ accent, title, reset });
        } else if (i == 1) {
            try w.print("{s}", .{accent});
            for (0..title.len) |_| try w.writeAll("─");
            try w.print("{s}\n", .{reset});
        } else if (i - 2 < visible_len) {
            const line = visible[i - 2];
            try w.print("{s}{s}{s}", .{ accent, line.key, reset });
            var pad = key_width - line.key.len + 3;
            while (pad > 0) : (pad -= 1) try w.writeAll(" ");
            try w.print("{s}\n", .{line.value});
        } else {
            try w.print("{s}\n", .{reset});
        }
    }

    try w.flush();
}

// ── CLI ──────────────────────────────────────────────────────────────────────

fn printHelp(io: std.Io) !void {
    const text =
        \\minfetch — a tiny, fast system information tool.
        \\
        \\Usage: minfetch [options]
        \\
        \\Options:
        \\  -h, --help       Show this help text
        \\  -v, --version    Show the version
        \\      --no-color   Disable colors
        \\      --no-logo    Hide the distro logo
        \\      --logo <id>  Force a logo by ID, or "none" to hide it
        \\      --list-logos List the available logo IDs
        \\      --test-logos Print every logo once for inspection
        \\      --debug      Show detected values on stderr
        \\      --setup      Reopen the interactive setup screen
        \\
        \\The logo ID is the ID= field from /etc/os-release, or "tux".
        \\The first interactive run opens a setup screen; choices are saved to
        \\~/.config/minfetch/config and can be changed with --setup.
        \\minfetch reads /proc and /sys directly. No daemon, no dependencies.
        \\
    ;
    var buf: [1024]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &buf);
    try fw.interface.writeAll(text);
    try fw.interface.flush();
}

fn printVersion(io: std.Io) !void {
    var buf: [128]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &buf);
    try fw.interface.print("minfetch {s}\n", .{version});
    try fw.interface.flush();
}

fn printMessage(io: std.Io, comptime fmt: []const u8, args: anytype) !void {
    var buf: [1024]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &buf);
    try fw.interface.print(fmt, args);
    try fw.interface.flush();
}

fn printError(io: std.Io, message: []const u8, arg: ?[]const u8) void {
    var buf: [1024]u8 = undefined;
    var fw = std.Io.File.stderr().writerStreaming(io, &buf);
    const w = &fw.interface;
    if (arg) |a| {
        w.print("minfetch: {s}: {s}\n", .{ message, a }) catch {};
    } else {
        w.print("minfetch: {s}\n", .{message}) catch {};
    }
    w.writeAll("Try 'minfetch --help' for more information.\n") catch {};
    w.flush() catch {};
}

// ── Setup TUI ────────────────────────────────────────────────────────────────

const SetupKey = enum { up, down, left, right, toggle, save, cancel, all, none, other };

fn readSetupKey() ?SetupKey {
    var byte: [1]u8 = undefined;
    const n = std.posix.read(std.posix.STDIN_FILENO, &byte) catch return null;
    if (n == 0) return null; // VTIME expired

    return switch (byte[0]) {
        'k', 'K' => .up,
        'j', 'J' => .down,
        'h', 'H' => .left,
        'l', 'L' => .right,
        ' ' => .toggle,
        '\r', '\n' => .save,
        'q', 'Q', 3 => .cancel, // 3 = Ctrl-C, handled here because ISIG is off
        'a', 'A' => .all,
        'n', 'N' => .none,
        0x1b => readSetupEscape(),
        else => .other,
    };
}

fn readSetupEscape() SetupKey {
    var seq: [2]u8 = undefined;
    const n1 = std.posix.read(std.posix.STDIN_FILENO, seq[0..1]) catch return .cancel;
    if (n1 == 0 or seq[0] != '[') return .cancel;
    const n2 = std.posix.read(std.posix.STDIN_FILENO, seq[1..2]) catch return .cancel;
    if (n2 == 0) return .cancel;
    return switch (seq[1]) {
        'A' => .up,
        'B' => .down,
        'C' => .right,
        'D' => .left,
        else => .other,
    };
}

/// Rows used by the two field columns; the last row holds Logo and Colors.
const setup_rows = (all_fields.len + 1) / 2;

const SetupCell = struct { row: usize, col: usize };

fn setupCell(cursor: usize) SetupCell {
    if (cursor < all_fields.len) {
        return .{ .row = cursor % setup_rows, .col = cursor / setup_rows };
    }
    return .{ .row = setup_rows, .col = cursor - all_fields.len };
}

fn setupCursor(row: usize, col: usize) usize {
    if (row == setup_rows) return all_fields.len + @min(col, 1);
    return col * setup_rows + row;
}

fn drawSetupCell(w: *std.Io.Writer, selected: bool, checked: bool, label: []const u8) !void {
    if (selected) try w.writeAll("\x1b[7m");
    try w.print("  [{c}] {s:<10}", .{ if (checked) @as(u8, 'x') else ' ', label });
    if (selected) try w.writeAll("\x1b[0m");
}

fn drawSetup(w: *std.Io.Writer, config: *const Config, cursor: usize, path: []const u8, first_run: bool) !void {
    try w.writeAll("\x1b[2J\x1b[H");
    if (config.color) try w.writeAll("\x1b[1;36m");
    try w.writeAll("minfetch setup");
    if (config.color) try w.writeAll("\x1b[0m");
    try w.writeAll("\n");
    if (first_run) try w.writeAll("First run: choose what minfetch shows.\n");
    try w.writeAll("\u{2190}\u{2191}\u{2193}\u{2192} or hjkl move \u{00b7} space toggle " ++
        "\u{00b7} a all \u{00b7} n none \u{00b7} enter save \u{00b7} q cancel\n\n");

    const active = setupCell(cursor);
    for (0..setup_rows + 1) |row| {
        if (row == setup_rows) try w.writeAll("\n");

        const left = setupCursor(row, 0);
        try drawSetupCell(w, active.row == row and active.col == 0, setupChecked(config, left), setupLabel(left));
        try w.writeAll("   ");
        const right = setupCursor(row, 1);
        try drawSetupCell(w, active.row == row and active.col == 1, setupChecked(config, right), setupLabel(right));
        try w.writeAll("\n");
    }

    try w.print("\nConfig: {s}\n", .{path});
}

fn setupLabel(cursor: usize) []const u8 {
    if (cursor < all_fields.len) return all_fields[cursor].label;
    return if (cursor == all_fields.len) "Logo" else "Colors";
}

fn setupChecked(config: *const Config, cursor: usize) bool {
    if (cursor < all_fields.len) return config.enabled[cursor];
    return if (cursor == all_fields.len) config.logo else config.color;
}

fn toggleSetup(config: *Config, cursor: usize) void {
    if (cursor < all_fields.len) {
        config.enabled[cursor] = !config.enabled[cursor];
    } else if (cursor == all_fields.len) {
        config.logo = !config.logo;
    } else {
        config.color = !config.color;
    }
}

/// Interactive setup. Returns the chosen config when the user saves, or null
/// when they cancel. The file is written only on save.
fn runSetup(io: std.Io, path: []const u8, initial: Config, first_run: bool) ?Config {
    const original = std.posix.tcgetattr(std.posix.STDIN_FILENO) catch return null;
    var raw = original;
    raw.lflag.ICANON = false;
    raw.lflag.ECHO = false;
    raw.lflag.ISIG = false;
    raw.cc[@backingInt(std.posix.V.MIN)] = 0;
    raw.cc[@backingInt(std.posix.V.TIME)] = 1;
    std.posix.tcsetattr(std.posix.STDIN_FILENO, .NOW, raw) catch return null;

    var out_buf: [8192]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &out_buf);
    const w = &fw.interface;

    w.writeAll("\x1b[?1049h\x1b[?25l") catch return null;
    defer {
        w.writeAll("\x1b[0m\x1b[?25h\x1b[?1049l") catch {};
        w.flush() catch {};
        std.posix.tcsetattr(std.posix.STDIN_FILENO, .NOW, original) catch {};
    }

    var config = initial;
    var cursor: usize = 0;
    var saved = false;

    while (true) {
        drawSetup(w, &config, cursor, path, first_run) catch return null;
        w.flush() catch return null;

        const key = readSetupKey() orelse continue;
        const cell = setupCell(cursor);
        switch (key) {
            .up => cursor = setupCursor(if (cell.row == 0) setup_rows else cell.row - 1, cell.col),
            .down => cursor = setupCursor(if (cell.row == setup_rows) 0 else cell.row + 1, cell.col),
            .left, .right => cursor = setupCursor(cell.row, 1 - cell.col),
            .toggle => toggleSetup(&config, cursor),
            .all => for (&config.enabled) |*enabled| {
                enabled.* = true;
            },
            .none => for (&config.enabled) |*enabled| {
                enabled.* = false;
            },
            .save => {
                saved = true;
                break;
            },
            .cancel => break,
            .other => {},
        }
    }

    if (!saved) return null;

    saveConfig(io, path, &config) catch |err| {
        printError(io, "could not save configuration", @errorName(err));
        return null;
    };
    return config;
}

// ── Debug tools ──────────────────────────────────────────────────────────────

/// `--list-logos`: every ID accepted by `--logo`.
fn printLogoList(io: std.Io) !void {
    var buf: [4096]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &buf);
    const w = &fw.interface;
    try w.writeAll("Supported logos (pass an ID to --logo):\n");
    for (logo_table) |entry| {
        try w.print("  {s:<10} {s}\n", .{ entry.id, entry.name });
    }
    try w.flush();
}

/// `--test-logos`: print every logo art once, in order, for eyeballing.
fn printAllLogos(io: std.Io, palette: Palette) !void {
    var out_buf: [8192]u8 = undefined;
    var fw = std.Io.File.stdout().writerStreaming(io, &out_buf);
    const w = &fw.interface;
    const accent = palette.accent orelse "";
    const reset = palette.reset();
    const colors_on = palette.accent != null;

    for (logo_table) |entry| {
        try w.print("{s}{s} ({s}){s}\n", .{ accent, entry.name, entry.id, reset });
        for (entry.art.lines) |line| {
            try writeLogoLine(w, line, colors_on);
            try w.writeAll("\n");
        }
        try w.print("{s}\n", .{reset});
    }
    try w.flush();
}

/// `--debug`: explain what was detected, on stderr, without touching the report.
fn printDebug(
    io: std.Io,
    os: OsInfo,
    logo_id: []const u8,
    tty: bool,
    no_color_flag: bool,
    no_color_env: bool,
    color_on: bool,
) void {
    var buf: [1024]u8 = undefined;
    var fw = std.Io.File.stderr().writerStreaming(io, &buf);
    const w = &fw.interface;
    w.writeAll("minfetch debug\n") catch {};
    w.print("  os-release ID : \"{s}\"\n", .{os.id}) catch {};
    w.print("  PRETTY_NAME   : \"{s}\"\n", .{os.pretty}) catch {};
    w.print("  ANSI_COLOR    : \"{s}\"\n", .{os.ansi}) catch {};
    w.print("  logo          : {s}\n", .{logo_id}) catch {};
    w.print("  stdout is tty : {}\n", .{tty}) catch {};
    w.print("  --no-color    : {}\n", .{no_color_flag}) catch {};
    w.print("  NO_COLOR set  : {}\n", .{no_color_env}) catch {};
    w.print("  colors on     : {}\n", .{color_on}) catch {};
    w.flush() catch {};
}

fn run(init: std.process.Init) !u8 {
    const io = init.io;
    const alloc = init.arena.allocator();

    var no_color = false;
    var no_logo = false;
    var list_logos = false;
    var test_logos = false;
    var debug = false;
    var setup = false;
    var logo_override: ?[]const u8 = null;

    var args = init.minimal.args.iterate();
    _ = args.next();
    while (args.next()) |arg| {
        if (eql(arg, "-h") or eql(arg, "--help")) {
            try printHelp(io);
            return 0;
        } else if (eql(arg, "-v") or eql(arg, "--version")) {
            try printVersion(io);
            return 0;
        } else if (eql(arg, "--no-color")) {
            no_color = true;
        } else if (eql(arg, "--no-logo")) {
            no_logo = true;
        } else if (eql(arg, "--list-logos")) {
            list_logos = true;
        } else if (eql(arg, "--test-logos")) {
            test_logos = true;
        } else if (eql(arg, "--debug")) {
            debug = true;
        } else if (eql(arg, "--setup")) {
            setup = true;
        } else if (eql(arg, "--logo")) {
            logo_override = args.next() orelse {
                printError(io, "missing value for --logo", null);
                return 1;
            };
        } else if (std.mem.startsWith(u8, arg, "--logo=")) {
            logo_override = arg["--logo=".len..];
        } else {
            printError(io, "unknown argument", arg);
            return 1;
        }
    }

    if (list_logos) {
        try printLogoList(io);
        return 0;
    }

    if (logo_override) |override| {
        if (eql(override, "none")) {
            no_logo = true;
        } else if (findLogo(override) == null) {
            printError(io, "unknown logo (try --list-logos)", override);
            return 1;
        }
    }

    const is_tty = std.Io.File.stdout().isTty(io) catch false;
    const stdin_tty = std.Io.File.stdin().isTty(io) catch false;
    const config_file = configPath(alloc, init);
    var config = Config.defaults();
    var config_exists = false;
    if (config_file) |path| {
        if (loadConfig(io, alloc, path)) |loaded| {
            config = loaded;
            config_exists = true;
        }
    }

    if (setup) {
        if (config_file == null or !is_tty or !stdin_tty) {
            printError(io, "setup needs an interactive terminal", null);
            return 1;
        }
        if (runSetup(io, config_file.?, config, !config_exists)) |saved| {
            config = saved;
            try printMessage(io, "Saved configuration to {s}\n", .{config_file.?});
        } else {
            try printMessage(io, "Setup cancelled; nothing saved.\n", .{});
        }
        return 0;
    }

    // Ask on the first interactive run; utility and debug commands never block.
    if (!config_exists and is_tty and stdin_tty and !debug and !test_logos and
        envValue(init, "MINFETCH_NO_SETUP") == null)
    {
        if (config_file) |path| {
            if (runSetup(io, path, config, true)) |saved| {
                config = saved;
            }
        }
    }

    const os = readOsInfo(io, alloc);
    const no_color_env = envValue(init, "NO_COLOR") != null;
    const color_on = is_tty and !no_color and !no_color_env and config.color;
    const palette = Palette{ .accent = if (color_on) try makeAccent(alloc, os.ansi) else null };
    const logo_id = if (logo_override) |override| override else resolveLogoId(os.id);

    if (debug) {
        printDebug(io, os, if (no_logo) "none" else logo_id, is_tty, no_color, no_color_env, color_on);
    }

    if (test_logos) {
        try printAllLogos(io, palette);
        return 0;
    }

    var report = Report{};

    report.add("OS", os.pretty);

    const vendor = readDmi(io, alloc, "sys_vendor");
    const product = readDmi(io, alloc, "product_name");
    if (product orelse vendor) |host| {
        report.add("Host", host);
    }

    if (combineNames(alloc, readDmi(io, alloc, "board_vendor"), readDmi(io, alloc, "board_name"))) |board| {
        report.add("Board", board);
    }

    {
        const bios_version = readDmi(io, alloc, "bios_version");
        const bios_date = readDmi(io, alloc, "bios_date");
        if (bios_version) |b_version| {
            if (bios_date) |b_date| {
                report.add("BIOS", std.fmt.allocPrint(alloc, "{s} ({s})", .{ b_version, b_date }) catch b_version);
            } else {
                report.add("BIOS", b_version);
            }
        } else if (bios_date) |b_date| {
            report.add("BIOS", b_date);
        }
    }

    if (readLine(io, alloc, "/proc/sys/kernel/osrelease")) |kernel| {
        const full = std.fmt.allocPrint(alloc, "{s} {s}", .{ kernel, @tagName(builtin.cpu.arch) }) catch kernel;
        report.add("Kernel", full);
    }

    if (readInit(io, alloc)) |init_name| {
        report.add("Init", init_name);
    }

    if (readLine(io, alloc, "/proc/uptime")) |uptime| {
        const secs = std.fmt.parseInt(u64, std.mem.sliceTo(uptime, '.'), 10) catch 0;
        var buf: [48]u8 = undefined;
        report.add("Uptime", alloc.dupe(u8, formatUptime(&buf, secs)) catch "<1m");
    }

    if (readLoad(io, alloc)) |load| {
        report.add("Load", load);
    }

    if (countProcesses(io)) |procs| {
        report.add("Processes", std.fmt.allocPrint(alloc, "{d}", .{procs}) catch "");
    }

    if (readPackages(io, alloc, init)) |pkgs| {
        report.add("Packages", pkgs);
    }

    if (envValue(init, "SHELL")) |shell| {
        report.add("Shell", std.fs.path.basename(shell));
    }

    const desktop = envValue(init, "XDG_CURRENT_DESKTOP") orelse envValue(init, "DESKTOP_SESSION");
    if (desktop) |de| {
        const name = if (std.mem.lastIndexOfScalar(u8, de, ':')) |colon| de[colon + 1 ..] else de;
        report.add("Desktop", name);
    }

    if (envValue(init, "XDG_SESSION_TYPE")) |session| {
        const pretty = if (eql(session, "wayland")) "Wayland" else if (eql(session, "x11")) "X11" else if (eql(session, "tty")) "TTY" else session;
        report.add("Session", pretty);
    }

    if (detectTerminal(io, alloc, init) orelse envValue(init, "TERM")) |term| {
        report.add("Terminal", term);
    }

    if (envValue(init, "LC_ALL") orelse envValue(init, "LANG")) |locale| {
        report.add("Locale", locale);
    }

    if (readTimezone(io, alloc)) |timezone| {
        report.add("Timezone", timezone);
    }

    if (readDisplay(io, alloc)) |display| {
        report.add("Display", display);
    }

    const cpu = readCpuInfo(io, alloc);
    {
        var cores_buf: [32]u8 = undefined;
        const cores = if (cpu.physical > 0)
            std.fmt.bufPrint(&cores_buf, "{d}C/{d}T", .{ cpu.physical, cpu.threads }) catch "?"
        else
            std.fmt.bufPrint(&cores_buf, "{d}T", .{cpu.threads}) catch "?";

        var freq_buf: [64]u8 = undefined;
        var freq: []const u8 = "";
        if (cpu.max_khz > 0) {
            var max_buf: [16]u8 = undefined;
            const max_ghz = formatGhz(&max_buf, cpu.max_khz);
            if (cpu.min_khz > 0 and cpu.min_khz < cpu.max_khz) {
                var min_buf: [16]u8 = undefined;
                const min_ghz = formatGhz(&min_buf, cpu.min_khz);
                freq = std.fmt.bufPrint(&freq_buf, " @ {s}-{s} GHz", .{ min_ghz, max_ghz }) catch "";
            } else {
                freq = std.fmt.bufPrint(&freq_buf, " @ {s} GHz", .{max_ghz}) catch "";
            }
        }

        const value = if (cpu.governor) |governor|
            std.fmt.allocPrint(alloc, "{s} ({s}){s} [{s}]", .{ cpu.model, cores, freq, governor }) catch cpu.model
        else
            std.fmt.allocPrint(alloc, "{s} ({s}){s}", .{ cpu.model, cores, freq }) catch cpu.model;
        report.add("CPU", value);
    }

    if (readCaches(io, alloc)) |caches| {
        report.add("Cache", caches);
    }

    if (readGpuNames(io, alloc)) |gpu| {
        report.add("GPU", gpu);
    }

    if (readMemInfo(io, alloc)) |mem| {
        var used_buf: [32]u8 = undefined;
        var total_buf: [32]u8 = undefined;
        const used = mem.total - mem.available;
        const value = std.fmt.allocPrint(alloc, "{s} / {s} ({d}%)", .{
            humanSize(&used_buf, used),
            humanSize(&total_buf, mem.total),
            percent(used, mem.total),
        }) catch "";
        report.add("Memory", value);

        if (mem.swap_total > 0) {
            var swap_used_buf: [32]u8 = undefined;
            var swap_total_buf: [32]u8 = undefined;
            const swap_used = mem.swap_total - mem.swap_free;
            const swap_value = std.fmt.allocPrint(alloc, "{s} / {s}", .{
                humanSize(&swap_used_buf, swap_used),
                humanSize(&swap_total_buf, mem.swap_total),
            }) catch "";
            report.add("Swap", swap_value);
        }
    }

    if (readDiskUsage("/")) |disk| {
        var used_buf: [32]u8 = undefined;
        var total_buf: [32]u8 = undefined;
        var value = std.fmt.allocPrint(alloc, "{s} / {s} ({d}%)", .{
            humanSize(&used_buf, disk.used),
            humanSize(&total_buf, disk.total),
            percent(disk.used, disk.used + disk.free),
        }) catch "";
        if (readFsType(io, alloc, "/")) |fs_type| {
            value = std.fmt.allocPrint(alloc, "{s} - {s}", .{ value, fs_type }) catch value;
        }
        report.add("Disk", value);
    }

    if (readNetwork(io, alloc)) |network| {
        report.add("Network", network);
    }

    if (readBattery(io, alloc)) |battery| {
        report.add("Battery", battery);
    }

    if (readTemperature(io, alloc)) |temperature| {
        report.add("Temp", temperature);
    }

    const show_logo = !no_logo and (config.logo or logo_override != null);
    const logo = if (show_logo) selectLogo(logo_id) else Logo{ .lines = &.{} };
    try render(io, alloc, init, &report, logo, palette, &config);
    return 0;
}

pub fn main(init: std.process.Init) u8 {
    return run(init) catch 1;
}

test "humanSize" {
    var buf: [32]u8 = undefined;
    try std.testing.expectEqualStrings("1 GiB", humanSize(&buf, 1 << 30));
    try std.testing.expectEqualStrings("1.5 GiB", humanSize(&buf, (1 << 30) + (1 << 29)));
    try std.testing.expectEqualStrings("512 MiB", humanSize(&buf, 512 << 20));
}

test "formatUptime" {
    var buf: [48]u8 = undefined;
    try std.testing.expectEqualStrings("1d 2h 3m", formatUptime(&buf, 86_400 + 2 * 3_600 + 3 * 60));
    try std.testing.expectEqualStrings("5m", formatUptime(&buf, 300));
}

test "logo table is well formed" {
    for (logo_table, 0..) |entry, i| {
        try std.testing.expect(entry.id.len > 0);
        try std.testing.expect(entry.name.len > 0);
        try std.testing.expect(entry.art.lines.len > 0);
        for (logo_table[i + 1 ..]) |other| {
            try std.testing.expect(!eql(entry.id, other.id));
        }
    }
}

test "logo lookup and fallback" {
    try std.testing.expect(findLogo("cachyos") != null);
    try std.testing.expect(findLogo("void") != null);
    try std.testing.expect(findLogo("nope") == null);

    try std.testing.expectEqualStrings("arch", resolveLogoId("arch"));
    try std.testing.expectEqualStrings("tux", resolveLogoId("plan9"));

    try std.testing.expectEqual(logos.arch.lines.len, selectLogo("arch").lines.len);
    try std.testing.expectEqual(logos.tux.lines.len, selectLogo("plan9").lines.len);
}

test "visibleLen ignores ANSI escapes" {
    try std.testing.expectEqual(@as(usize, 3), visibleLen("\x1b[38;5;6mabc"));
    try std.testing.expectEqual(@as(usize, 3), visibleLen("a\x1b[1;31mb\x1b[0mc"));
    try std.testing.expectEqual(@as(usize, 0), visibleLen("\x1b[0m"));
    try std.testing.expectEqual(@as(usize, 1), visibleLen("─"));
}

test "parseCacheSize" {
    try std.testing.expectEqual(@as(u64, 32 * 1024), parseCacheSize("32K") orelse 0);
    try std.testing.expectEqual(@as(u64, 9 * 1024 * 1024), parseCacheSize("9M") orelse 0);
    try std.testing.expectEqual(@as(u64, 1024), parseCacheSize("1024") orelse 0);
    try std.testing.expect(parseCacheSize("") == null);
}

test "formatGhz" {
    var buf: [16]u8 = undefined;
    try std.testing.expectEqualStrings("4.10", formatGhz(&buf, 4_100_000));
    try std.testing.expectEqualStrings("0.80", formatGhz(&buf, 800_000));
}

test "combineNames" {
    const alloc = std.testing.allocator;
    const combined = combineNames(alloc, "ASUSTeK COMPUTER INC.", "PRIME H310M-R R2.0") orelse
        return error.OutOfMemory;
    defer alloc.free(combined);
    try std.testing.expectEqualStrings("ASUSTeK COMPUTER INC. PRIME H310M-R R2.0", combined);

    const already = combineNames(alloc, "ASUSTeK", "ASUSTeK PRIME") orelse return error.OutOfMemory;
    try std.testing.expectEqualStrings("ASUSTeK PRIME", already);
}

test "field registry" {
    for (all_fields, 0..) |field, i| {
        try std.testing.expect(field.id.len > 0);
        try std.testing.expect(field.label.len > 0);
        for (all_fields[i + 1 ..]) |other| {
            try std.testing.expect(!eql(field.id, other.id));
            try std.testing.expect(!eql(field.label, other.label));
        }
    }

    var config = Config.defaults();
    for (config.enabled) |enabled| try std.testing.expect(enabled);
    try std.testing.expect(fieldEnabled(&config, "CPU"));

    config.enabled[fieldIndexById("cpu").?] = false;
    try std.testing.expect(!fieldEnabled(&config, "CPU"));
    try std.testing.expect(fieldEnabled(&config, "OS"));
}

test "setup grid round-trips every cursor" {
    var seen: [all_fields.len + 2]bool = @splat(false);
    for (0..all_fields.len + 2) |cursor| {
        const cell = setupCell(cursor);
        try std.testing.expect(cell.row <= setup_rows);
        try std.testing.expect(cell.col <= 1);
        try std.testing.expectEqual(cursor, setupCursor(cell.row, cell.col));

        const slot = cell.row * 2 + cell.col;
        try std.testing.expect(!seen[slot]);
        seen[slot] = true;
    }
    for (seen) |occupied| try std.testing.expect(occupied);
}

test "parseBool" {
    try std.testing.expectEqual(true, parseBool("true").?);
    try std.testing.expectEqual(true, parseBool("1").?);
    try std.testing.expectEqual(false, parseBool("off").?);
    try std.testing.expect(parseBool("maybe") == null);
}
