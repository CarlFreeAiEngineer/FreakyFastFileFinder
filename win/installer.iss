; The Windows installer: target\F4-Setup-VERSION.exe, made by
;   uv run win/build.py --installer     (needs Inno Setup: winget install JRSoftware.InnoSetup)
; Installs for the current user only, with no administrator prompt, into
; %LOCALAPPDATA%\Programs\F4, the folder `build.py --install` uses and the
; logon task points at. F4 itself asks for administrator rights once, on its
; first start, for the fast reading of NTFS disks (specs/windows-app.md).
#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId={{6F4F4F4F-46F4-4F46-9F4F-F4F4F4F4F4F4}
AppName=F4
AppVersion={#Version}
AppVerName=F4 (FreakyFastFileFinder) {#Version}
AppPublisher=Carl Free
AppPublisherURL=https://FreakyFastFileFinder.com
AppSupportURL=https://FreakyFastFileFinder.com
DefaultDirName={localappdata}\Programs\F4
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target
OutputBaseFilename=F4-Setup-{#Version}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=F4 (FreakyFastFileFinder)
UninstallDisplayIcon={app}\F4.exe
LicenseFile=..\LICENSE
CloseApplications=no

[Files]
Source: "..\target\F4-windows\F4.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\F4-windows\bin\f4.exe"; DestDir: "{app}\bin"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\F4"; Filename: "{app}\F4.exe"; Comment: "Find any file before you finish typing its name"

[Run]
Filename: "{app}\F4.exe"; Description: "Start F4 now"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\FreakyFastFileFinder"

[Code]
// A running F4 holds its two programs open. The service may run as
// administrator, where taskkill from here cannot reach it, so it is asked to
// quit the way the app asks (POST /quit; it saves the index first). Then the
// tray app is ended.
procedure StopF4();
var
  R: Integer;
begin
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -ExecutionPolicy Bypass -Command "try { $p = (Get-Content -Raw (Join-Path $env:LOCALAPPDATA ''FreakyFastFileFinder\service.json'') | ConvertFrom-Json).port; ' +
    'Invoke-WebRequest -UseBasicParsing -Method Post -TimeoutSec 5 (''http://127.0.0.1:'' + $p + ''/quit'') | Out-Null; ' +
    'for ($i = 0; $i -lt 100; $i++) { Start-Sleep -Milliseconds 200; Invoke-WebRequest -UseBasicParsing -TimeoutSec 1 (''http://127.0.0.1:'' + $p + ''/status'') | Out-Null } } catch {}"',
    '', SW_HIDE, ewWaitUntilTerminated, R);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/im F4.exe /f', '', SW_HIDE, ewWaitUntilTerminated, R);
  Sleep(500);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopF4();
  Result := '';
end;

// Uninstall: stop F4, take away Start at login (the Run entry, and the logon
// task if there is one: deleting a task made as administrator asks through
// UAC once).
procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  R: Integer;
begin
  if Step = usUninstall then
  begin
    StopF4();
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'F4');
    if Exec(ExpandConstant('{sys}\schtasks.exe'), '/query /tn "F4 indexer"', '', SW_HIDE, ewWaitUntilTerminated, R) and (R = 0) then
      ShellExec('runas', ExpandConstant('{sys}\schtasks.exe'), '/delete /tn "F4 indexer" /f', '', SW_HIDE, ewWaitUntilTerminated, R);
  end;
end;
