# Installs, starts, installs again while it runs, and uninstalls. usage: installer-check.ps1 <setup>
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = 'Stop'

$folder = "$env:LOCALAPPDATA\Programs\Pulse"
$data = "$env:LOCALAPPDATA\Pulse"
$link = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Pulse.lnk"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{7D0E3C0B-5A5F-4C39-9C0E-7B8F1D2A6E41}_is1'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$quiet = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
$script:wrong = $false

function Check([string] $what, $ok) {
    "{0}: {1}" -f $what, $(if ($ok) { 'yes' } else { 'NO' })
    if (-not $ok) { $script:wrong = $true }
}
function Runs { [bool](Get-Process Pulse -ErrorAction SilentlyContinue) }
function At-Start { (Get-ItemProperty $run -ErrorAction SilentlyContinue).Pulse }
function Photo([string] $file) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
    [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
    $picture.Save($file)
}

$setup = (Resolve-Path $Setup).Path
$done = Start-Process $setup "$quiet /TASKS=startup /LOG=$PWD\setup.log" -Wait -PassThru
Check 'the setup ends well' ($done.ExitCode -eq 0)
Check 'the program is there' (Test-Path "$folder\Pulse.exe")
Check 'it stands in the start menu' (Test-Path $link)
Check 'it is in the list of programs' ((Get-ItemProperty $entry -ErrorAction SilentlyContinue).DisplayVersion)
Check 'it starts with Windows' ((At-Start) -like '*Pulse.exe" --tray')

Start-Process "$folder\Pulse.exe"
Start-Sleep 15
Check 'it runs' (Runs)
try { Photo "$PWD\screen.png" } catch { "no photo of the screen: $_" }
$done = Start-Process "$folder\Pulse.exe" '--quit' -Wait -PassThru
Check 'it quits when asked' (($done.ExitCode -eq 0) -and -not (Runs))
Check 'its data lies with the user' (Test-Path "$data\settings.txt")
Check 'and not next to the program' (-not (Test-Path "$folder\Pulse-data"))

Start-Process "$folder\Pulse.exe"
Start-Sleep 10
$done = Start-Process $setup $quiet -Wait -PassThru
Check 'a new version goes over a running one' (($done.ExitCode -eq 0) -and -not (Runs) -and (Test-Path "$folder\Pulse.exe"))

$done = Start-Process "$folder\unins000.exe" $quiet -Wait -PassThru
for ($i = 0; $i -lt 30 -and (Test-Path $folder); $i++) { Start-Sleep -Milliseconds 500 }
Check 'the folder is gone' (-not (Test-Path $folder))
Check 'the entry in the start menu is gone' (-not (Test-Path $link))
Check 'the entry in the list of programs is gone' (-not (Test-Path $entry))
Check 'nothing starts with Windows' (-not (At-Start))
Check 'the data is still there' (Test-Path "$data\settings.txt")

if ($script:wrong) {
    Get-Content setup.log -Tail 60 -ErrorAction SilentlyContinue
    exit 1
}
