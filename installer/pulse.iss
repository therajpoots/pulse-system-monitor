; The installer for Windows, made with Inno Setup:
;   ISCC.exe /DVersion=1.2.3 /DProgram=..\target\release\pulse.exe pulse.iss
; Pulse goes into the folder of the user, so nobody needs to be an administrator, and it can go on
; updating itself.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Program
  #define Program "..\target\release\pulse.exe"
#endif

[Setup]
AppId={{7D0E3C0B-5A5F-4C39-9C0E-7B8F1D2A6E41}
AppName=Pulse
AppVersion={#Version}
AppVerName=Pulse {#Version}
AppPublisher=therajpoots
AppPublisherURL=https://github.com/therajpoots/pulse-system-monitor
AppSupportURL=https://github.com/therajpoots/pulse-system-monitor/issues
AppUpdatesURL=https://github.com/therajpoots/pulse-system-monitor/releases
AppComments=System monitor: GPU, FPS, temperatures, network, battery and more
VersionInfoVersion={#Version}
VersionInfoDescription=Installer of Pulse
PrivilegesRequired=lowest
DefaultDirName={autopf}\Pulse
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=.
OutputBaseFilename=Pulse-Setup
SetupIconFile=..\assets\pulse.ico
UninstallDisplayIcon={app}\Pulse.exe
UninstallDisplayName=Pulse {#Version}
WizardStyle=modern
WizardSmallImageFile=small.bmp
Compression=lzma2/max
SolidCompression=yes
; Pulse is asked to quit below; Windows' own way would only hide its window
CloseApplications=no

[Tasks]
Name: "desktop"; Description: "Icon on the desktop"; Flags: unchecked
Name: "startup"; Description: "Start with Windows, next to the clock"; Flags: unchecked

[Files]
Source: "{#Program}"; DestDir: "{app}"; DestName: "Pulse.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Pulse"; Filename: "{app}\Pulse.exe"; Comment: "What this PC is really doing"
Name: "{autodesktop}\Pulse"; Filename: "{app}\Pulse.exe"; Tasks: desktop

[Registry]
; the same entry that Pulse writes when it is switched on in its settings
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Pulse"; ValueData: """{app}\Pulse.exe"" --tray"; Tasks: startup
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Pulse"; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "{app}\Pulse.exe"; Description: "Start Pulse now"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; saves and quits, and the battery charges as always again
Filename: "{app}\Pulse.exe"; Parameters: "--leave"; Flags: runhidden waituntilterminated; RunOnceId: "leave"

[UninstallDelete]
; what an update has left behind
Type: files; Name: "{app}\Pulse.exe.*"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Old: String;
  Answer: Integer;
begin
  Old := ExpandConstant('{app}\Pulse.exe');
  if FileExists(Old) then
  begin
    Exec(Old, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Answer);
    { still in use, by the small program that holds the charge limit: then it can be renamed, and Pulse
      tidies it up at its next start }
    if not DeleteFile(Old) then
      RenameFile(Old, Old + '.prev');
  end;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: String;
begin
  Data := ExpandConstant('{localappdata}\Pulse');
  if (CurUninstallStep = usPostUninstall) and DirExists(Data) and not UninstallSilent then
    if MsgBox('Also delete the settings, the history and the screen time of Pulse?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(Data, True, True, True);
end;
