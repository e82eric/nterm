param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string] $Destination,

    [switch] $SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$source = Join-Path $PSScriptRoot 'out\bin'
$resourceSource = Join-Path $PSScriptRoot 'out\share'
$destinationPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)

if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot 'build.ps1')
}

# The pinned ConPTY package of the build, including with -SkipBuild.
$conpty = & (Join-Path $PSScriptRoot 'conpty.ps1')
$conptyVersion = $conpty.Version
$architecture = $conpty.Architecture
$conptyDll = $conpty.Dll
$conptyHost = $conpty.Host

# nterm starts the session daemon from beside itself. Every pane's shell runs in
# it, on the conpty.dll beside it, with the OpenConsole.exe that goes with that.
$files = @('nterm.exe', 'nterm-daemon.exe', 'conpty.dll', 'OpenConsole.exe')
$fileSources = @{
    'nterm.exe' = Join-Path $source 'nterm.exe'
    'nterm-daemon.exe' = Join-Path $source 'nterm-daemon.exe'
    'conpty.dll' = $conptyDll
    'OpenConsole.exe' = $conptyHost
}
foreach ($file in $files) {
    $path = $fileSources[$file]
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Missing build output: $path"
    }
}

New-Item -ItemType Directory -Path $destinationPath -Force | Out-Null
$themeSource = Join-Path $resourceSource 'ghostty\themes'
$terminfoSource = Join-Path $resourceSource 'terminfo\ghostty.terminfo'
if (-not (Test-Path -LiteralPath $themeSource -PathType Container)) {
    throw "Missing bundled themes: $themeSource. Run build.ps1."
}
if (-not (Test-Path -LiteralPath $terminfoSource -PathType Leaf)) {
    throw "Missing terminfo source: $terminfoSource. Run build.ps1."
}
$compiledTerminfoPaths = @('terminfo\78\xterm-ghostty', 'terminfo\x\xterm-ghostty')
$hasCompiledTerminfo = $false
foreach ($relativePath in $compiledTerminfoPaths) {
    if (Test-Path -LiteralPath (Join-Path $resourceSource $relativePath) -PathType Leaf) {
        $hasCompiledTerminfo = $true
        break
    }
}
if (-not $hasCompiledTerminfo) {
    throw "Missing compiled xterm-ghostty terminfo database. Run build.ps1."
}
$kept = @()
foreach ($file in $files) {
    try {
        Copy-Item -LiteralPath $fileSources[$file] -Destination (Join-Path $destinationPath $file) -Force
    }
    catch {
        # A daemon that is running holds its file, and the files it loaded.
        # Its shells are worth more than the new build: the rest is deployed,
        # and these are replaced by a deploy after the daemon has ended.
        $running = Get-Process -Name 'nterm-daemon' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -eq (Join-Path $destinationPath 'nterm-daemon.exe') }
        if (-not $running -or $file -eq 'nterm.exe') {
            throw
        }
        $kept += $file
    }
}
if ($kept) {
    Write-Warning "Not replaced, because the session daemon is running from $destinationPath`: $($kept -join ', ')"
}
# An nterm that was here before had it.
Remove-Item -LiteralPath (Join-Path $destinationPath 'ghostty.dll') -ErrorAction SilentlyContinue

# nterm finds the themes, and its daemon the terminfo that a pane's shell is given,
# in the share folder beside the executables or above them.
$resourceDestination = Join-Path $destinationPath 'share'
New-Item -ItemType Directory -Path $resourceDestination -Force | Out-Null
# nterm holds the Lua modules a config can require.
foreach ($directory in @('ghostty', 'terminfo', 'nterm')) {
    Copy-Item -LiteralPath (Join-Path $resourceSource $directory) -Destination $resourceDestination -Recurse -Force
}

Write-Host "Deployed $($files -join ', ') to $destinationPath"
Write-Host "ConPTY version: $conptyVersion ($architecture)"
