; DupeLens installer (Inno Setup 6). Build with tools\build-installer.ps1, which passes the version and paths.
#ifndef MyVersion
  #define MyVersion "0.9.0"
#endif
#ifndef StageDir
  #define StageDir "..\dist\DupeLens-" + MyVersion
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif
#define MyAppName "DupeLens"
#define MyExe "dupelens.exe"

[Setup]
; Fixed identity: installing a newer version replaces the old one in place and keeps user data.
AppId={{6F2C8E3A-5B1D-4C77-9E0A-D0FE1E5B2A41}
AppName={#MyAppName}
AppVersion={#MyVersion}
AppVerName={#MyAppName} {#MyVersion}
AppPublisher=automatebd.xyz
AppPublisherURL=https://automatebd.xyz
AppSupportURL=https://imamchowdhury.com
AppCopyright=Copyright (C) 2026 Imam Chowdhury
AppComments=Find duplicate files of any kind (pictures, videos, audio, documents) and look-alike pictures, and remove the extras safely
VersionInfoVersion={#MyVersion}.0
VersionInfoProductName={#MyAppName}
VersionInfoDescription={#MyAppName} Setup
VersionInfoCompany=automatebd.xyz
VersionInfoCopyright=Copyright (C) 2026 Imam Chowdhury
; Per-user by default (no administrator rights). The user may choose "for all users" in the first dialog.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
UsePreviousAppDir=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=dupelens.ico
UninstallDisplayIcon={app}\{#MyExe}
UninstallDisplayName={#MyAppName}
LicenseFile={#StageDir}\LICENSE.txt
OutputDir={#OutDir}
OutputBaseFilename=DupeLens-Setup-{#MyVersion}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
WizardSizePercent=110
CloseApplications=yes
RestartApplications=no
CloseApplicationsFilter=*.exe
ShowLanguageDialog=no
UninstallLogMode=append
; Unsigned build: Windows SmartScreen may show "unknown publisher" until the installer is code-signed.
; To sign, add:  SignTool=signtool  (and define it with the Inno Setup compiler's /S option).

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\{#MyExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\demo-pristine\*"; DestDir: "{app}\demo-pristine"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyExe}"; Comment: "Find and remove duplicate photos"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyExe}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Only files the installer created. User data in %LOCALAPPDATA%\DupeLens is handled in [Code] (never deleted silently).
Type: filesandordirs; Name: "{app}\demo-pristine"

[Code]
function DataDir: String;
begin
  Result := ExpandConstant('{localappdata}\DupeLens');
end;

{ True when the user still has photos that were removed with DupeLens and can be restored. }
function HasHeldPhotos: Boolean;
var
  R: TFindRec;
  Dir: String;
begin
  Result := False;
  Dir := DataDir + '\Removed files';
  if not DirExists(Dir) then Exit;
  if FindFirst(Dir + '\*', R) then
  try
    repeat
      if (R.Name <> '.') and (R.Name <> '..') then
      begin
        Result := True;
        Break;
      end;
    until not FindNext(R);
  finally
    FindClose(R);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  D: String;
begin
  if CurUninstallStep <> usPostUninstall then Exit;
  { the licence key belongs to the installation: uninstalling removes it (also for silent uninstalls) }
  DeleteFile(DataDir + '\license.key');
  D := DataDir;
  if (not DirExists(D)) or UninstallSilent then Exit;   { silent uninstall always keeps user data }
  if HasHeldPhotos then
  begin
    MsgBox('DupeLens was removed, but your data was kept on purpose.' + #13#10#13#10 +
           'Photos you removed with DupeLens are still stored (restorable) in:' + #13#10 + D + '\Removed files' + #13#10#13#10 +
           'Reinstall DupeLens and use History > Restore to put them back, or delete that folder yourself when you no longer need them. ' +
           'Photos removed on network drives are in a folder named "DupeLens Removed Files" on that drive.',
           mbInformation, MB_OK);
    Exit;
  end;
  if MsgBox('Also delete your DupeLens settings, history and file index?' + #13#10#13#10 +
            'Choose No to keep them for a future reinstall. Your photos are never touched either way.',
            mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
  begin
    DeleteFile(D + '\index.db');
    DeleteFile(D + '\index.db-wal');
    DeleteFile(D + '\index.db-shm');
    DeleteFile(D + '\last-outcome.json');
    DeleteFile(D + '\last-outcome.tmp');
    DelTree(D + '\demo', True, True, True);
    RemoveDir(D + '\Removed files');
    RemoveDir(D);
  end;
end;
