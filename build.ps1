# Build nterm, with what it takes from the ghostty submodule, and install it into
# out/ (bin, share) ready to run or deploy.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$prefix = Join-Path $PSScriptRoot 'out'
if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'ghostty\build.zig') -PathType Leaf)) {
    throw 'Missing ghostty submodule. Run git submodule update --init.'
}

# An nterm or a session daemon running from out\bin holds its programs and
# libraries, which cannot then be written over. They can be renamed: what is
# running keeps the old files under their new names, and the build puts new
# ones in their places. The old files are deleted by the first build after
# whatever held them has ended.
$bin = Join-Path $prefix 'bin'
$aside = @()
if (Test-Path -LiteralPath $bin -PathType Container) {
    Get-ChildItem -LiteralPath $bin -File -Filter '*.old-*' |
        Remove-Item -Force -ErrorAction SilentlyContinue
    $stamp = Get-Date -Format 'yyyyMMddHHmmss'
    foreach ($file in Get-ChildItem -LiteralPath $bin -File | Where-Object { $_.Extension -in '.exe', '.dll' }) {
        try {
            # Opening it alone fails while anything has it loaded.
            [System.IO.File]::Open($file.FullName, 'Open', 'ReadWrite', 'None').Dispose()
        }
        catch [System.IO.IOException] {
            Rename-Item -LiteralPath $file.FullName -NewName "$($file.Name).old-$stamp"
            $aside += $file
        }
    }
}

try {
    # Themes, terminfo and shell integration.
    $zig = if ($env:ZIG) { $env:ZIG } else { 'zig' }
    Push-Location -LiteralPath (Join-Path $PSScriptRoot 'resources')
    try {
        & $zig build --prefix $prefix
        if ($LASTEXITCODE -ne 0) {
            throw "The build of the resources failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
    }
    & (Join-Path $PSScriptRoot 'conpty.ps1') $bin

    # It has zig build Ghostty's two libraries, which are linked into the programs.
    & cargo build --release --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $target = Join-Path $PSScriptRoot 'target\release'
    # The session daemon is a default member of the workspace, and npick
    # is the client a shell in a pane asks nterm for pickers and panes with.
    foreach ($program in 'nterm.exe', 'nterm-daemon.exe', 'npick.exe') {
        Copy-Item -LiteralPath (Join-Path $target $program) -Destination $bin -Force
    }
}
finally {
    # A file the build did not make again goes back, also when the build
    # failed: something that was running may be all that had it.
    foreach ($file in $aside) {
        if (-not (Test-Path -LiteralPath $file.FullName)) {
            Copy-Item -LiteralPath "$($file.FullName).old-$stamp" -Destination $file.FullName
        }
    }
}
if ($aside) {
    Write-Warning "In use, so kept under another name until the next build: $($aside.Name -join ', '). What is running keeps the old build."
}
# Lua modules a config can require, e.g. require("nterm.git"), and the NTerm
# PowerShell module a profile imports. The daemon names this folder to its
# shells as NTERM_SHARE.
$share = Join-Path $prefix 'share\nterm'
New-Item -ItemType Directory -Path $share -Force | Out-Null
foreach ($folder in @('lua', 'powershell', 'claude')) {
    $installed = Join-Path $share $folder
    if (Test-Path -LiteralPath $installed) {
        Remove-Item -LiteralPath $installed -Recurse -Force
    }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $folder) -Destination $share -Recurse
}

Write-Host "Built $(Join-Path $prefix 'bin\nterm.exe')"
