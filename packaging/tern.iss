; Builds dist\TernSetup.exe, a per-user installer (no admin rights).
; Run packaging\build-setup.ps1, which builds Tern, fetches the latest Blinkseek
; release from the Spotlight repository and then calls this.

#ifndef AppVersion
  #define AppVersion "0.3.1"
#endif
#ifndef BuildDir
  #define BuildDir "..\target\release"
#endif

[Setup]
AppId={{B3D2A7F4-6C1E-4F0A-8E55-7A1D9C2E4B10}
AppName=Tern
AppVersion={#AppVersion}
AppPublisher=Starmarine06
AppPublisherURL=https://github.com/Starmarine06/tern
AppSupportURL=https://github.com/Starmarine06/tern/issues
AppUpdatesURL=https://github.com/Starmarine06/tern/releases
VersionInfoVersion={#AppVersion}
LicenseFile=..\LICENSE
DefaultDirName={localappdata}\Programs\Tern
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=TernSetup
SetupIconFile=..\assets\tern.ico
UninstallDisplayIcon={app}\tern.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "files"; Description: "Open folders and Win+E in Tern instead of Explorer"; GroupDescription: "Make Tern your:"
Name: "dock"; Description: "Replace the taskbar with the Tern dock, and start it when I sign in"; GroupDescription: "Make Tern your:"

[Files]
Source: "{#BuildDir}\tern-files.exe"; DestDir: "{app}"; DestName: "tern.exe"; Flags: ignoreversion
Source: "{#BuildDir}\tern-shell.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\BlinkseekSetup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Check: NeedBlinkseek

[Icons]
Name: "{autoprograms}\Tern"; Filename: "{app}\tern.exe"
Name: "{autoprograms}\Tern dock"; Filename: "{app}\tern-shell.exe"; Parameters: "--dock"
Name: "{autoprograms}\Tern - give me the taskbar back"; Filename: "{app}\tern-shell.exe"; Parameters: "--restore"

[UninstallDelete]
; Copies stepped aside by updates.
Type: files; Name: "{app}\*.old*"

[Run]
; Blinkseek is what the dock's Search opens. Skipped when it is already there.
Filename: "{tmp}\BlinkseekSetup.exe"; Parameters: "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART"; StatusMsg: "Installing Blinkseek..."; Flags: waituntilterminated; Check: NeedBlinkseek
Filename: "{app}\tern.exe"; Parameters: "--make-default"; StatusMsg: "Setting Tern as the folder opener..."; Flags: runhidden waituntilterminated; Tasks: files
Filename: "{app}\tern-shell.exe"; Parameters: "--dock"; Flags: nowait runhidden; Tasks: dock; Check: not Relaunch
; An update started from a running dock puts it back.
Filename: "{app}\tern-shell.exe"; Parameters: "--dock"; Flags: nowait runhidden; Check: Relaunch
Filename: "{app}\tern.exe"; Description: "Open Tern"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Back to Explorer and the Windows taskbar before the files go.
Filename: "{app}\tern-shell.exe"; Parameters: "--restore"; Flags: runhidden waituntilterminated; RunOnceId: "RestoreTaskbar"
Filename: "{app}\tern.exe"; Parameters: "--restore-explorer"; Flags: runhidden waituntilterminated; RunOnceId: "RestoreExplorer"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM tern-shell.exe"; Flags: runhidden; RunOnceId: "StopDock"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM tern.exe"; Flags: runhidden; RunOnceId: "StopTern"

[Code]
function Relaunch: Boolean;
var
  N: Integer;
begin
  Result := False;
  for N := 1 to ParamCount do
    if CompareText(ParamStr(N), '/RELAUNCH') = 0 then Result := True;
end;

function NeedBlinkseek: Boolean;
begin
  Result := not FileExists(ExpandConstant('{localappdata}\Programs\Blinkseek\blinkseek.exe'));
end;

{ A running program can be renamed but not overwritten, so an open Tern window
  does not block an update. Old copies are cleared next time. }
procedure MoveAside(Name: String);
var
  N: Integer;
begin
  if not FileExists(Name) then Exit;
  if DeleteFile(Name) then Exit;
  for N := 1 to 99 do
    if RenameFile(Name, ChangeFileExt(Name, '.old' + IntToStr(N))) then Exit;
end;

procedure ClearOld(Dir: String);
var
  N: Integer;
begin
  DeleteFile(Dir + '\tern.old');
  for N := 1 to 99 do
    DeleteFile(Dir + '\tern.old' + IntToStr(N));
end;

{ An update: stop the dock and the Win+E listener, then step the old files aside. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Dir: String;
begin
  Result := '';
  Dir := ExpandConstant('{app}');
  if FileExists(Dir + '\tern-shell.exe') then
  begin
    Exec(Dir + '\tern-shell.exe', '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Sleep(2000);
  end;
  Exec('powershell.exe',
    '-NoProfile -WindowStyle Hidden -Command "Get-CimInstance Win32_Process -Filter ''Name=tern.exe'' | Where-Object CommandLine -match ''--hotkey'' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
  ClearOld(Dir);
  MoveAside(Dir + '\tern.exe');
  MoveAside(Dir + '\tern-shell.exe');
end;
