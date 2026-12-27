; Installer für FerroFiles (Inno Setup 6.7 oder neuer), gebaut von build-installer.ps1.
; Installiert nur für das eigene Benutzerkonto, deshalb ohne Adminrechte.

#ifndef Version
  #error Bitte ueber build-installer.ps1 bauen
#endif
#ifndef Exe
  #define Exe "target\release\FerroFiles.exe"
#endif

[Setup]
AppId={{6B0E2C1F-6C0E-4B7C-9E0B-8E3B7B1F4A52}
AppName=FerroFiles
AppVersion={#Version}
AppVerName=FerroFiles
AppPublisher=FerroApps
AppPublisherURL=https://ferroapps.de
AppSupportURL=https://github.com/chrxscode/ferrofiles/issues
VersionInfoVersion={#Version}
VersionInfoDescription=FerroFiles Setup
PrivilegesRequired=lowest
DefaultDirName={autopf}\FerroFiles
DisableProgramGroupPage=yes
DisableWelcomePage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=assets\ferrofiles.ico
UninstallDisplayIcon={app}\FerroFiles.exe
WizardStyle=modern dynamic
WizardSmallImageFile=assets\ferrofiles.png
WizardSmallImageFileDynamicDark=assets\ferrofiles.png
ShowLanguageDialog=no
CloseApplications=yes
RestartApplications=no
Compression=lzma2/max
SolidCompression=yes
OutputDir=dist
; Ohne Version im Namen: ferroapps.de verlinkt releases/latest/download/FerroFiles-Setup.exe
OutputBaseFilename=FerroFiles-Setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[CustomMessages]
en.SetDefault=Use FerroFiles as default file manager
de.SetDefault=FerroFiles als Standard-Dateimanager verwenden
en.StillRunning=FerroFiles is still running. Please close it, then click OK.
de.StillRunning=FerroFiles läuft noch. Bitte schließe es und klicke dann auf OK.
en.DeleteSettings=Delete your FerroFiles settings too (tabs, pinned folders, language)?
de.DeleteSettings=Auch deine Einstellungen von FerroFiles löschen (Tabs, angeheftete Ordner, Sprache)?

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "setdefault"; Description: "{cm:SetDefault}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FerroFiles"; Filename: "{app}\FerroFiles.exe"
Name: "{autodesktop}\FerroFiles"; Filename: "{app}\FerroFiles.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\FerroFiles.exe"; Parameters: "--set-default"; Tasks: setdefault
Filename: "{app}\FerroFiles.exe"; Description: "{cm:LaunchProgram,FerroFiles}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Sonst öffneten sich Ordner nach dem Deinstallieren nicht mehr.
Filename: "{app}\FerroFiles.exe"; Parameters: "--remove-default"; RunOnceId: "RemoveDefault"

[UninstallDelete]
; Reste des eingebauten Updates
Type: files; Name: "{app}\FerroFiles.exe.old"
Type: files; Name: "{app}\FerroFiles.exe.new"

[Code]
const
  Running = 'FerroFilesInstalled';

function InitializeUninstall(): Boolean;
begin
  Result := True;
  while Result and CheckForMutexes(Running) do
    Result := (not UninstallSilent) and (MsgBox(CustomMessage('StillRunning'), mbInformation, MB_OKCANCEL) = IDOK);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Dir: String;
begin
  Dir := ExpandConstant('{userappdata}\FerroFiles');
  if (Step = usPostUninstall) and (not UninstallSilent) and DirExists(Dir) then
    if MsgBox(CustomMessage('DeleteSettings'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(Dir, True, True, True);
end;
