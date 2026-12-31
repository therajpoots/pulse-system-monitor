# Runs Pulse as administrator while one program loads a file from the internet and two others read a file of the
# user, and looks whether Pulse has written down who that was, where it went and how much it was. The machines of
# GitHub allow both.
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = "Stop"

$folder = Join-Path ([IO.Path]::GetTempPath()) "pulse-trail-check"
Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory "$folder\Pulse-data" | Out-Null
Copy-Item $Program "$folder\Pulse.exe"
Set-Content "$folder\Pulse-data\settings.txt" "trail_on=1`ntrail_files=1`nupdate_check=0" -Encoding ascii

$letters = Join-Path ([Environment]::GetFolderPath("MyDocuments")) "Pulse check"
New-Item -ItemType Directory -Force $letters | Out-Null
$letter = Join-Path $letters "letter.txt"
[IO.File]::WriteAllText($letter, ("nothing to see here`r`n" * 150000))
$letterSize = (Get-Item $letter).Length

$pulse = Start-Process "$folder\Pulse.exe" -ArgumentList "--tab", "privacy", "--section", "trail" -PassThru
try {
    Start-Sleep 25
    if ($pulse.HasExited) { throw "Pulse ended by itself with code $($pulse.ExitCode)" }
    (logman query -ets | Select-String "Pulse", "GpuWidget") -join "`n"
    curl.exe -sSL -o "$folder\loaded" https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64
    $loaded = (Get-Item "$folder\loaded").Length
    Write-Host "curl has loaded $loaded bytes"
    # one reads it in pieces, the other maps it into its memory
    cmd.exe /c "type `"$letter`" > NUL"
    findstr.exe /c:"never there" $letter
    $global:LASTEXITCODE = 0

    # every two minutes it is written to the disk
    $trail = $null
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep 3
        if ($pulse.HasExited) { throw "Pulse ended by itself with code $($pulse.ExitCode)" }
        $file = Get-ChildItem "$folder\Pulse-data\trail" -Filter "2*.txt" -ErrorAction SilentlyContinue | Select-Object -Last 1
        if (-not $file) { continue }
        $trail = Get-Content $file.FullName -Encoding utf8
        if (($trail -match "curl.exe") -and ($trail -match "findstr.exe")) { break }
    }
    $used = $pulse.TotalProcessorTime.TotalSeconds
    Write-Host ("Pulse has used {0:N1} s of one processor in {1:N0} s" -f $used, ((Get-Date) - $pulse.StartTime).TotalSeconds)
    if (-not $trail) { throw "nothing was written down" }
    $trail | ForEach-Object { $_ -replace "`t", " | " } | Select-Object -First 120

    $about = $null
    $curl = 0; $names = @(); $read = 0; $opened = $false
    foreach ($line in $trail) {
        $parts = $line -split "`t"
        if ($parts[0] -eq "program") {
            $about = Split-Path $parts[1] -Leaf
            if ($about -eq "curl.exe") { $parts[2] -split ";" | ForEach-Object { $curl += [long]($_ -split ",")[0] } }
        }
        if ($parts[0] -eq "place" -and $about -eq "curl.exe") { $names += $parts[1] }
        if ($parts[0] -eq "file" -and $parts[3] -like "*\letter.txt") {
            if ($about -eq "cmd.exe") { $read = [long]$parts[1] }
            if ($about -eq "findstr.exe") { $opened = $true }
        }
    }
    Write-Host "curl: $curl bytes from $($names -join ', '); cmd has read $read of $letterSize bytes, findstr has opened it: $opened"
    if ($curl -lt $loaded -or $curl -gt $loaded * 1.2 + 200000) { throw "curl has loaded $loaded bytes, Pulse says $curl" }
    if (-not ($names -match "github")) { throw "the names of the places are missing" }
    if ($read -lt $letterSize) { throw "cmd has read $letterSize bytes of the letter, Pulse says $read" }
    if (-not $opened) { throw "findstr has opened the letter, and Pulse does not say so" }
} finally {
    if (-not $pulse.HasExited) { $pulse.Kill() }
    logman stop PulseTrafficTrace -ets 2>&1 | Out-Null
    logman stop PulseFileTrace -ets 2>&1 | Out-Null
    logman stop GpuWidgetPresentTrace -ets 2>&1 | Out-Null
    Remove-Item $letters -Recurse -Force -ErrorAction SilentlyContinue
    $global:LASTEXITCODE = 0
}
