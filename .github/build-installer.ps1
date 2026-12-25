# Makes Pulse-Setup.exe with Inno Setup. usage: build-installer.ps1 <program>
param([Parameter(Mandatory)] [string] $Program)
$ErrorActionPreference = 'Stop'

$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
$compiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $compiler)) {
    choco install innosetup --yes --no-progress | Out-Null
}
& $compiler /Q "/DVersion=$version" "/DProgram=$((Resolve-Path $Program).Path)" "/O$PWD" installer/pulse.iss
if ($LASTEXITCODE) { throw "Inno Setup ended with $LASTEXITCODE" }
$file = Get-Item Pulse-Setup.exe
"$($file.Name) $version, $($file.Length) bytes"
