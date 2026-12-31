#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef MyAppFileVersion
  #define MyAppFileVersion "0.1.0.0"
#endif
#ifndef MySourceExe
  #define MySourceExe "..\target\release\voxpup.exe"
#endif
#ifndef MyOutputDir
  #define MyOutputDir "..\dist"
#endif

[Setup]
AppId={{8F6C2B41-9E3A-4D7B-A812-5C3E1F9B4021}
AppMutex=VoxPupSingleInstanceMutex
AppName=VoxPup
AppVersion={#MyAppVersion}
AppVerName=VoxPup {#MyAppVersion}
AppPublisher=DEADALWAYS-4545
AppPublisherURL=https://github.com/DEADALWAYS-4545/VoxPup
AppSupportURL=https://github.com/DEADALWAYS-4545/VoxPup/issues
AppUpdatesURL=https://github.com/DEADALWAYS-4545/VoxPup/releases
DefaultDirName={localappdata}\Programs\VoxPup
DefaultGroupName=VoxPup
UsePreviousAppDir=yes
UsePreviousTasks=yes
CloseApplications=yes
RestartApplications=no
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#MyOutputDir}
OutputBaseFilename=VoxPup-Setup-{#MyAppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\voxpup.ico
UninstallDisplayName=VoxPup
UninstallDisplayIcon={app}\voxpup.exe
VersionInfoVersion={#MyAppFileVersion}
VersionInfoProductName=VoxPup
VersionInfoProductVersion={#MyAppFileVersion}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MySourceExe}"; DestDir: "{app}"; DestName: "voxpup.exe"; Flags: ignoreversion

[Icons]
Name: "{group}\VoxPup"; Filename: "{app}\voxpup.exe"
Name: "{group}\Uninstall VoxPup"; Filename: "{uninstallexe}"
Name: "{autodesktop}\VoxPup"; Filename: "{app}\voxpup.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\voxpup.exe"; Description: "Launch VoxPup"; Flags: nowait runasoriginaluser; Check: IsAppUpdate
Filename: "{app}\voxpup.exe"; Description: "{cm:LaunchProgram,VoxPup}"; Flags: nowait postinstall skipifsilent; Check: not IsAppUpdate

[Code]
var
  MaintenancePage: TWizardPage;
  RadioUpdate: TNewRadioButton;
  RadioRepair: TNewRadioButton;
  RadioUninstall: TNewRadioButton;
  ExistingUninstallString: String;
  IsExistingInstall: Boolean;

function IsAppUpdate: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), '/APPUPDATE=1') = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function GetExistingUninstallString: String;
var
  SubKey: String;
begin
  Result := '';
  SubKey := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{8F6C2B41-9E3A-4D7B-A812-5C3E1F9B4021}_is1';
  if RegQueryStringValue(HKCU, SubKey, 'UninstallString', Result) then Exit;
  if RegQueryStringValue(HKLM, SubKey, 'UninstallString', Result) then Exit;
  if RegQueryStringValue(HKLM32, SubKey, 'UninstallString', Result) then Exit;
end;

procedure InitializeWizard;
var
  Desc: TNewStaticText;
begin
  ExistingUninstallString := GetExistingUninstallString;
  IsExistingInstall := (ExistingUninstallString <> '') and (not IsAppUpdate) and (not WizardSilent);

  if IsExistingInstall then
  begin
    MaintenancePage := CreateCustomPage(
      wpWelcome,
      'Existing VoxPup Installation Detected',
      'Choose how you would like to proceed. Your settings and avatars will be preserved during Update and Repair.'
    );

    Desc := TNewStaticText.Create(MaintenancePage);
    Desc.Parent := MaintenancePage.Surface;
    Desc.Caption := 'Select an action for VoxPup {#MyAppVersion}:';
    Desc.Top := 0;
    Desc.Left := 0;
    Desc.Width := MaintenancePage.SurfaceWidth;

    RadioUpdate := TNewRadioButton.Create(MaintenancePage);
    RadioUpdate.Parent := MaintenancePage.Surface;
    RadioUpdate.Caption := 'Update VoxPup to {#MyAppVersion} (keep settings)';
    RadioUpdate.Top := 28;
    RadioUpdate.Left := 8;
    RadioUpdate.Width := MaintenancePage.SurfaceWidth - 16;
    RadioUpdate.Checked := True;

    RadioRepair := TNewRadioButton.Create(MaintenancePage);
    RadioRepair.Parent := MaintenancePage.Surface;
    RadioRepair.Caption := 'Repair installation (reinstall files, keep settings)';
    RadioRepair.Top := 56;
    RadioRepair.Left := 8;
    RadioRepair.Width := MaintenancePage.SurfaceWidth - 16;

    RadioUninstall := TNewRadioButton.Create(MaintenancePage);
    RadioUninstall.Parent := MaintenancePage.Surface;
    RadioUninstall.Caption := 'Uninstall VoxPup';
    RadioUninstall.Top := 84;
    RadioUninstall.Left := 8;
    RadioUninstall.Width := MaintenancePage.SurfaceWidth - 16;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  ResultCode: Integer;
  UninstExe: String;
begin
  Result := True;
  if IsExistingInstall and (CurPageID = MaintenancePage.ID) and RadioUninstall.Checked then
  begin
    UninstExe := RemoveQuotes(ExistingUninstallString);
    if Exec(UninstExe, '', '', SW_SHOW, ewNoWait, ResultCode) then
    begin
      Result := False;
      WizardForm.Close;
    end
    else
    begin
      MsgBox('Failed to launch the uninstaller: ' + SysErrorMessage(ResultCode), mbError, MB_OK);
      Result := False;
    end;
  end;
end;
