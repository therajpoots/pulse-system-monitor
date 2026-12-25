# Builds Pulse in release mode.
# Usage:  .\build.ps1          (output: pulse.exe next to this script)
#
# Toolchain: Rust stable (x86_64-pc-windows-gnu) + WinLibs MinGW-w64 (installed
# via `winget install BrechtSanders.WinLibs.POSIX.MSVCRT`) for the 64-bit
# assembler that Rust's bundled dlltool needs. The old Dev-C++ in C:\Dev-Cpp is
# removed from PATH for the build because its 32-bit binutils break linking.
$winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -like 'BrechtSanders.WinLibs*' } |
    ForEach-Object { Join-Path $_.FullName 'mingw64\bin' } |
    Where-Object { Test-Path $_ } |
    Select-Object -First 1
$cleanPath = ($env:Path -split ';' | Where-Object { $_ -and ($_ -notmatch 'Dev-Cpp') }) -join ';'
$env:Path = "$env:USERPROFILE\.cargo\bin;$winlibs;$cleanPath"
Set-Location $PSScriptRoot
cargo build --release
if ($LASTEXITCODE -eq 0) {
    $target = "$PSScriptRoot\pulse.exe"
    Remove-Item "$PSScriptRoot\pulse.prev.exe" -Force -ErrorAction SilentlyContinue
    try {
        Copy-Item "$PSScriptRoot\target\release\pulse.exe" $target -Force -ErrorAction Stop
    } catch {
        # a running Pulse keeps the file locked: a running exe may be renamed, so park it and copy again
        Rename-Item $target "$PSScriptRoot\pulse.prev.exe" -Force
        Copy-Item "$PSScriptRoot\target\release\pulse.exe" $target -Force
        Write-Host "Pulse was running: the old exe was parked as pulse.prev.exe; restart Pulse to use the new build."
    }
    Write-Host "Built: $target"
    # the single standalone exe on the desktop
    $dist = Join-Path ([Environment]::GetFolderPath("Desktop")) "Pulse.exe"
    Remove-Item "$dist.prev" -Force -ErrorAction SilentlyContinue
    try {
        Copy-Item "$PSScriptRoot\target\release\pulse.exe" $dist -Force -ErrorAction Stop
    } catch {
        Rename-Item $dist "$dist.prev" -Force
        Copy-Item "$PSScriptRoot\target\release\pulse.exe" $dist -Force
    }
    Write-Host "Standalone: $dist"
    $info = (Get-Item $dist).VersionInfo
    Write-Host ("Version {0}  SHA-256 {1}" -f $info.FileVersion, (Get-FileHash $dist -Algorithm SHA256).Hash)
}
