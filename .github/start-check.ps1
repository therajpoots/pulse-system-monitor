# Runs the finished program once without a window and looks at its version information.
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = "Stop"

$file = Get-Item $Program
$info = $file.VersionInfo
$wanted = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
Write-Host ("{0}: {1:N0} bytes, version {2}" -f $file.Name, $file.Length, $info.FileVersion)
if ($info.FileVersion -ne $wanted) { throw "the file says version '$($info.FileVersion)', Cargo.toml says '$wanted'" }

$report = Join-Path ([IO.Path]::GetTempPath()) "pulse-start-check.txt"
Remove-Item $report -ErrorAction SilentlyContinue
$run = Start-Process $file.FullName -ArgumentList "--probe", "`"$report`"", "1" -PassThru
if (-not $run.WaitForExit(60000)) { $run.Kill(); throw "it did not end within a minute" }
if ($run.ExitCode -ne 0) { throw "it ended with code $($run.ExitCode)" }
if (-not (Test-Path $report)) { throw "it wrote no report" }
Get-Content $report -TotalCount 12
