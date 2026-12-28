//! What nterm installs beside its programs, into the prefix's share folder: the terminfo
//! of `xterm-ghostty`, Ghostty's shell integration, and the themes.
const std = @import("std");

pub fn build(b: *std.Build) !void {
    // Terminfo, whose source the submodule has as a constant.
    const encode = b.addExecutable(.{
        .name = "terminfo",
        .root_module = b.createModule(.{ .root_source_file = b.path("terminfo.zig"), .target = b.graph.host }),
    });
    encode.root_module.addAnonymousImport("terminfo", .{ .root_source_file = ghostty(b, "src/terminfo/main.zig") });
    const written = b.addWriteFiles();
    const source = written.addCopyFile(b.addRunArtifact(encode).captureStdOut(.{}), "ghostty.terminfo");
    b.getInstallStep().dependOn(&b.addInstallFile(source, "share/terminfo/ghostty.terminfo").step);

    const tic = b.addSystemCommand(&.{ try findTic(b), "-x", "-o" });
    const database = tic.addOutputFileArg("terminfo");
    tic.addFileArg(source);
    _ = tic.captureStdErr(.{});
    b.installDirectory(.{ .source_dir = database, .install_dir = .prefix, .install_subdir = "share/terminfo" });

    b.installDirectory(.{
        .source_dir = ghostty(b, "src/shell-integration"),
        .install_dir = .prefix,
        .install_subdir = "share/ghostty/shell-integration",
        .exclude_extensions = &.{".md"},
    });
    const themes = if (b.graph.host.result.os.tag == .windows) "themes_windows" else "themes";
    if (b.lazyDependency(themes, .{})) |package| b.installDirectory(.{
        .source_dir = package.path(""),
        .install_dir = .prefix,
        .install_subdir = "share/ghostty/themes",
        .exclude_extensions = &.{".md"},
    });

    // For the desktop entry that deploy.sh makes.
    if (b.graph.host.result.os.tag == .linux) {
        const icon = "share/icons/hicolor/128x128/apps/com.mitchellh.ghostty.png";
        b.getInstallStep().dependOn(&b.addInstallFile(ghostty(b, "images/gnome/128.png"), icon).step);
    }
}

/// A file of the submodule.
fn ghostty(b: *std.Build, path: []const u8) std.Build.LazyPath {
    return b.path(b.pathJoin(&.{ "../ghostty", path }));
}

/// The compiler of terminfo, which Git for Windows has too.
fn findTic(b: *std.Build) ![]const u8 {
    if (b.option([]const u8, "tic", "The tic to compile the terminfo with")) |path| return path;
    if (b.findProgram(.{ .names = &.{"tic"} })) |found| return found;
    for ([_][]const u8{ "ProgramFiles", "ProgramFiles(x86)" }) |folder| {
        const base = b.graph.environ_map.get(folder) orelse continue;
        if (b.findProgram(.{ .names = &.{b.fmt("{s}/Git/usr/bin/tic", .{base})} })) |found| return found;
    }
    std.log.err("the terminfo is compiled with tic, which is not found: install ncurses, or Git for Windows, or give -Dtic=<path>", .{});
    return error.TicNotFound;
}
