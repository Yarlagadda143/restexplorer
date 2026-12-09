[Setup]
AppId=RestExplorer.Local
AppName=RestExplorer
AppVersion=1.1.5
AppPublisher=RestExplorer
AppPublisherURL=https://github.com/Yarlagadda143/restexplorer
DefaultDirName={localappdata}\Programs\RestExplorer
DefaultGroupName=RestExplorer
UninstallDisplayIcon={app}\rustyfiles.exe
OutputBaseFilename=RestExplorer-Setup
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
InfoBeforeFile=INSTALL-NOTES.txt
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#PayloadDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\RestExplorer"; Filename: "{app}\rustyfiles.exe"
Name: "{group}\Uninstall RestExplorer"; Filename: "{uninstallexe}"
Name: "{userdesktop}\RestExplorer"; Filename: "{app}\rustyfiles.exe"; Tasks: desktopicon

[Code]
function PointsToInstalledApp(Key: String; ValueName: String): Boolean;
var
  Value: String;
begin
  Result := False;
  if RegQueryStringValue(HKCU, Key, ValueName, Value) then
    Result := Pos(Lowercase(ExpandConstant('{app}\rustyfiles.exe')),
                  Lowercase(Value)) > 0;
end;

function InitializeUninstall(): Boolean;
var
  Names: TArrayOfString;
  I: Integer;
  Active: Boolean;
begin
  Active :=
    PointsToInstalledApp('Software\Classes\Folder\shell\open\command', '') or
    PointsToInstalledApp('Software\Classes\Folder\shell\explore\command', '') or
    PointsToInstalledApp('Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command', '');

  if RegGetValueNames(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', Names) then
    for I := 0 to GetArrayLength(Names) - 1 do
      if PointsToInstalledApp('Software\Microsoft\Windows\CurrentVersion\Run', Names[I]) then
        Active := True;

  Result := not Active;

  if Active then
    MsgBox('Disable file manager integration and Start with Windows in RestExplorer before uninstalling.', mbError, MB_OK);
end;
