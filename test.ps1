# Run the tests of the nterm package with those that draw in several processes
# at a time. In one process they run one after another, on the one thread that
# Ghostty is used from, which takes most of the time of `cargo test`. All other
# tests run before them: some fail more often on a busy machine.
#
#   .\test.ps1                  all tests
#   .\test.ps1 -Parts 4 pages   those with "pages" in their name, as cargo test
#                               has it, four that draw at a time
[CmdletBinding()]
param(
    # How many tests that draw run at a time.
    [ValidateRange(1, 64)]
    [int] $Parts = 6,

    [Parameter(Position = 0, ValueFromRemainingArguments)]
    [string[]] $Filter = @()
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The modules whose tests draw. One that is in another module runs with the
# others: it only has none beside it.
$drawing = 'grid::tests::', 'picker::drawn_tests::'

# What cargo builds with these arguments, as it says it itself.
function Get-Artifact([string[]] $Arguments) {
    $manifest = Join-Path $PSScriptRoot 'Cargo.toml'
    $lines = & cargo @Arguments --manifest-path $manifest --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) {
        throw "cargo $Arguments failed with exit code $LASTEXITCODE"
    }
    $lines | ConvertFrom-Json | Where-Object { $_.reason -eq 'compiler-artifact' -and $_.executable }
}

function Start-Program([string] $Program, [string[]] $Arguments) {
    $start = [System.Diagnostics.ProcessStartInfo]::new($Program)
    $start.Arguments = ($Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' '
    $start.WorkingDirectory = $PSScriptRoot
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = $start.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    # Ghostty's library is there.
    $bin = Join-Path (Join-Path $PSScriptRoot 'out') 'bin'
    $start.EnvironmentVariables['PATH'] = $bin + [System.IO.Path]::PathSeparator + $env:PATH
    $process = [System.Diagnostics.Process]::Start($start)
    # Both are read as they come: a program waits once a pipe is full.
    [pscustomobject]@{
        Process = $process
        Out     = $process.StandardOutput.ReadToEndAsync()
        Error   = $process.StandardError.ReadToEndAsync()
    }
}

$daemon = Get-Artifact 'build', '-p', 'nterm-daemon' | Where-Object { $_.target.name -eq 'nterm-daemon' }
$programs = @(Get-Artifact 'test', '-p', 'nterm', '--no-run' | Where-Object { $_.profile.test } | ForEach-Object { $_.executable })

# Each part takes the next run of its queue once it is done with the last, so
# that the long ones need not be known. A test that draws is a run of its own.
$draws = [System.Collections.Generic.Queue[object]]::new()
$others = [System.Collections.Generic.Queue[object]]::new()
$listed = 0
foreach ($program in $programs) {
    # A test starts the daemon, which it looks for here. Not all versions of
    # cargo have it there.
    $beside = Join-Path (Split-Path (Split-Path $program)) (Split-Path $daemon.executable -Leaf)
    $built = Get-Item -LiteralPath $daemon.executable
    if (-not (Test-Path -LiteralPath $beside) -or (Get-Item -LiteralPath $beside).LastWriteTime -ne $built.LastWriteTime) {
        Copy-Item -LiteralPath $built.FullName -Destination $beside
    }

    $list = Start-Program $program (@('--list') + $Filter)
    $list.Process.WaitForExit()
    if ($list.Process.ExitCode -ne 0) {
        throw "$program does not list its tests:`n$($list.Error.Result)"
    }
    $names = @([regex]::Matches($list.Out.Result, '(?m)^(.+): test\r?$') | ForEach-Object { $_.Groups[1].Value })
    $listed += $names.Count
    $apart = @($names | Where-Object { $name = $_; $drawing | Where-Object { $name.Contains($_) } })
    foreach ($name in $apart) {
        $draws.Enqueue(@{ Name = $name; Program = $program; Arguments = @('--exact', $name); Tests = 1 })
    }
    if ($names.Count -gt $apart.Count) {
        $skip = $drawing | ForEach-Object { '--skip', $_ }
        $name = Split-Path $program -Leaf
        $others.Enqueue(@{ Name = $name; Program = $program; Arguments = @($skip) + $Filter; Tests = $names.Count - $apart.Count })
    }
}
if ($listed -eq 0) {
    throw "No test has $($Filter -join ' or ') in its name"
}

$all = @(@{ Name = 'others'; Queue = $others })
$all += for ($i = 1; $i -le [Math]::Min($Parts, $draws.Count); $i++) { @{ Name = "part $i"; Queue = $draws } }
foreach ($part in $all) {
    $part.Started = $null
    $part.Tests = 0
    $part.Seconds = 0
    $part.Run = $null
}
$counts = @{ passed = 0; failed = 0; ignored = 0 }
$failures = @()
$clock = [System.Diagnostics.Stopwatch]::StartNew()
try {
    do {
        $busy = $false
        foreach ($part in $all) {
            if ($part.Run -and $part.Run.Process.HasExited) {
                $run, $job, $part.Run = $part.Run, $part.Job, $null
                $run.Process.WaitForExit()
                $out = $run.Out.Result
                $ran = 0
                foreach ($result in [regex]::Matches($out, '(?m)^test result: .*')) {
                    foreach ($count in [regex]::Matches($result.Value, '(\d+) (passed|failed|ignored)')) {
                        $ran += [int] $count.Groups[1].Value
                        $counts[$count.Groups[2].Value] += [int] $count.Groups[1].Value
                    }
                }
                $part.Tests += $ran
                $part.Seconds = $clock.Elapsed.TotalSeconds - $part.Started
                if ($run.Process.ExitCode -ne 0 -or $ran -ne $job.Tests) {
                    # Of many tests, what those say that failed, unless the
                    # program ended before it had it.
                    $from = $out.IndexOf("`nfailures:")
                    if ($job.Tests -gt 1 -and $from -ge 0) {
                        $out = $out.Substring($from)
                    }
                    $what = "$($job.Name): exit code $($run.Process.ExitCode), $ran of $($job.Tests) tests ran"
                    $failures += "---- $what ----", $out.Trim(), $run.Error.Result.Trim()
                }
            }
            # Those that draw wait for the others, which are first in the list.
            $waits = $part -ne $all[0] -and $all[0].Run
            if (-not $part.Run -and -not $waits -and $part.Queue.Count -gt 0) {
                if ($null -eq $part.Started) {
                    $part.Started = $clock.Elapsed.TotalSeconds
                }
                $part.Job = $part.Queue.Dequeue()
                $part.Run = Start-Program $part.Job.Program $part.Job.Arguments
            }
            $busy = $busy -or $part.Run
        }
        Start-Sleep -Milliseconds 10
    } while ($busy)
}
finally {
    # It was interrupted.
    foreach ($part in $all | Where-Object { $_.Run }) {
        $part.Run.Process.Kill()
    }
}

$failures
foreach ($part in $all | Where-Object { $null -ne $_.Started }) {
    '{0}: {1} tests, {2:n1} s' -f $part.Name, $part.Tests, $part.Seconds
}
$ran = $counts.passed + $counts.failed + $counts.ignored
'{0} passed, {1} failed, {2} ignored, of {3} listed, in {4:n1} s' -f $counts.passed, $counts.failed, $counts.ignored, $listed, $clock.Elapsed.TotalSeconds
if ($failures -or $ran -ne $listed) {
    exit 1
}
