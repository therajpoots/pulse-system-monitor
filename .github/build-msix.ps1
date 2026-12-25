# Packs Pulse as an MSIX file.
# For the Microsoft Store, which signs it itself: build-msix.ps1 <program> -Name ... -Publisher ... -PublisherName ... -DisplayName ...
#   The names stand in Partner Center: the app > Product management > Product identity.
# For the page of a release: build-msix.ps1 <program> -Unsigned
#   Windows 11 installs it with Add-AppxPackage -AllowUnsigned, as an administrator.
param(
    [Parameter(Mandatory)] [string] $Program,
    [string] $Name = 'Pulse.SystemMonitor',
    [string] $Publisher = 'CN=Pulse',
    [string] $PublisherName = 'Pulse',
    [string] $DisplayName = 'Pulse',
    [string] $Out = 'Pulse.msix',
    [switch] $Unsigned
)
$ErrorActionPreference = 'Stop'

$kit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1 -ExpandProperty DirectoryName
if (-not $kit) { throw 'the Windows SDK with makeappx.exe is not there' }

# the Store takes no version that begins with 0 and keeps the last number for itself: 0.6.0 is 1.6.0.0
$own = [version](Get-Item $Program).VersionInfo.FileVersion
$major = if ($Unsigned) { $own.Major } else { $own.Major + 1 }
$version = '{0}.{1}.{2}.0' -f $major, $own.Minor, [Math]::Max($own.Build, 0)
# by this mark Windows knows a package that says itself that it has no signature
if ($Unsigned) { $Publisher += ', OID.2.25.311729368913984317654407730594956997722=1' }

$stage = Join-Path ([IO.Path]::GetTempPath()) "pulse-msix-$PID"
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item $stage -ItemType Directory | Out-Null
try {
    Copy-Item $Program "$stage\Pulse.exe"
    Copy-Item LICENSE "$stage\LICENSE.txt"
    Copy-Item installer\store\Assets "$stage\Assets" -Recurse

    $manifest = Get-Content installer\store\AppxManifest.xml -Raw -Encoding utf8
    $values = @{ Name = $Name; Publisher = $Publisher; PublisherName = $PublisherName; DisplayName = $DisplayName; Version = $version }
    foreach ($key in $values.Keys) {
        $manifest = $manifest.Replace("@$key@", [Security.SecurityElement]::Escape($values[$key]))
    }
    if ($manifest -match '@\w+@') { throw "nothing was filled in for $($Matches[0])" }
    [IO.File]::WriteAllText("$stage\AppxManifest.xml", $manifest)

    # the list of the pictures in all their sizes
    $config = "$stage.priconfig.xml"
    & "$kit\makepri.exe" createconfig /cf $config /dq en-US /o | Out-Null
    # all sizes in one list; as it is, the larger ones would go into packages of their own
    [xml]$settings = Get-Content $config
    $settings.SelectNodes('/resources/packaging') | ForEach-Object { $_.ParentNode.RemoveChild($_) | Out-Null }
    $settings.Save($config)
    & "$kit\makepri.exe" new /pr $stage /cf $config /mn "$stage\AppxManifest.xml" /of "$stage\resources.pri" /o | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "makepri ended with $LASTEXITCODE" }
    Remove-Item $config

    & "$kit\makeappx.exe" pack /d $stage /p $Out /o | Select-Object -Last 6
    if ($LASTEXITCODE -ne 0) { throw "makeappx ended with $LASTEXITCODE" }
    "{0}: {1} {2}, {3:N0} bytes" -f $Out, $Name, $version, (Get-Item $Out).Length
}
finally {
    Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
}
