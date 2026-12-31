# Installs the package as the Store would, or without a signature as the README says, starts it, looks at it
# and takes it away again.
# usage: msix-check.ps1 <package> <plain program> [-Certify | -Unsigned]
param([Parameter(Mandatory)] [string] $Package, [Parameter(Mandatory)] [string] $Program, [switch] $Certify, [switch] $Unsigned)
$ErrorActionPreference = 'Stop'
$script:wrong = $false

function Check([string] $what, $ok) {
    "{0}: {1}" -f $what, $(if ($ok) { 'yes' } else { 'NO' })
    if (-not $ok) { $script:wrong = $true }
}
function Photo([string] $file) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
    [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
    $picture.Save($file)
}
function Of-Package { Get-Process Pulse -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*\WindowsApps\*' } }

$Package = (Resolve-Path $Package).Path
$Program = (Resolve-Path $Program).Path
$kit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\signtool.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1 -ExpandProperty DirectoryName

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($Package)
$reader = New-Object IO.StreamReader ($zip.Entries | Where-Object FullName -eq 'AppxManifest.xml').Open()
[xml]$manifest = $reader.ReadToEnd()
$reader.Close()
$zip.Dispose()
$identity = $manifest.Package.Identity
if ($Unsigned) {
    powershell -NoProfile -Command "Add-AppxPackage -Path '$Package' -AllowUnsigned"
}
else {
    # signed with a certificate that only this machine trusts, in the place of the one of the Store
    $signed = Join-Path $PWD 'signed.msix'
    Copy-Item $Package $signed -Force
    $cert = New-SelfSignedCertificate -Type Custom -Subject $identity.Publisher -KeyUsage DigitalSignature -FriendlyName 'Pulse test' `
        -CertStoreLocation Cert:\CurrentUser\My -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    Export-Certificate -Cert $cert -FilePath test.cer | Out-Null
    Import-Certificate -FilePath test.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
    Import-Certificate -FilePath test.cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    & "$kit\signtool.exe" sign /fd SHA256 /sha1 $cert.Thumbprint $signed | Select-Object -Last 1
    Add-AppxPackage $signed
}
$app = Get-AppxPackage -Name $identity.Name
Check 'it is installed' $app
"  $($app.PackageFullName)"
Start-Process "shell:AppsFolder\$($app.PackageFamilyName)!Pulse"
Start-Sleep 15
Check 'it runs from the package' (Of-Package)
try { Photo "$PWD\msix.png" } catch { "no photo of the screen: $_" }
Start-Process $Program '--quit' -Wait
Check 'it quits when asked' (-not (Of-Package))
$data = @("$env:LOCALAPPDATA\Packages\$($app.PackageFamilyName)\LocalCache\Local\Pulse", "$env:LOCALAPPDATA\Pulse") | Where-Object { Test-Path "$_\settings.txt" }
Check 'its data lies in the folder of the package' ($data | Where-Object { $_ -like '*\Packages\*' })
"  $data"

# what the program says from inside the package
$report = "$PWD\inside.txt"
Remove-Item $report -ErrorAction SilentlyContinue
Invoke-CommandInDesktopPackage -PackageFamilyName $app.PackageFamilyName -AppId Pulse -Command "$($app.InstallLocation)\Pulse.exe" -Args "--probe `"$report`" 1"
for ($i = 0; $i -lt 60 -and -not (Test-Path $report); $i++) { Start-Sleep -Milliseconds 500 }
Start-Sleep 1
$said = Get-Content $report -ErrorAction SilentlyContinue
$inside = $said | Where-Object { $_ -like 'package:*' }
"  $inside"
# only to know: a package may be told less about the data used
$said | Where-Object { $_ -like 'data use:*' } | ForEach-Object { "  $_" }
Check 'it knows that it is a package' ($inside -like "*$($app.PackageFamilyName)*")
Check 'it knows that it is not from the Store' ($inside -like '*from the Store false*')
Check 'the start with Windows can be switched' ($inside -like '*on: true, off: false*')

if ($Certify) {
    # the same tests as in the Store
    $tool = "${env:ProgramFiles(x86)}\Windows Kits\10\App Certification Kit\appcert.exe"
    Remove-Item certification.xml -ErrorAction SilentlyContinue
    & $tool reset | Out-Null
    & $tool test -appxpackagepath $signed -reportoutputpath "$PWD\certification.xml" | Select-Object -Last 5
    [xml]$result = Get-Content certification.xml
    "certification: $($result.REPORT.OVERALL_RESULT)"
    foreach ($test in $result.SelectNodes('//TEST')) {
        if ($test.RESULT.InnerText -ne 'PASS') { "  {0}: {1}" -f $test.NAME, $test.RESULT.InnerText; $test.SelectNodes('.//MESSAGE') | ForEach-Object { "    $($_.TEXT)" } }
    }
    Check 'the certification kit is content' ($result.REPORT.OVERALL_RESULT -in 'PASS', 'WARNING')
}

Get-AppxPackage -Name $identity.Name | Remove-AppxPackage
Check 'it is gone' (-not (Get-AppxPackage -Name $identity.Name))
if ($script:wrong) { exit 1 }
