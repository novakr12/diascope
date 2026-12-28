#ifndef AppVersion
  #define AppVersion "0.1.2"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\windows\diascope"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist\windows"
#endif

[Setup]
AppId={{562D1D88-F83B-4041-913F-CD31C6CF08FE}
AppName=Diascope
AppVersion={#AppVersion}
AppPublisher=novakr12
AppPublisherURL=https://github.com/novakr12/diascope
DefaultDirName={autopf}\Diascope
DefaultGroupName=Diascope
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=force
SetupIconFile=diascope.ico
UninstallDisplayIcon={app}\diascope.ico
OutputDir={#OutputDir}
OutputBaseFilename=diascope-{#AppVersion}-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "diascope.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Diascope"; Filename: "{app}\diascope.exe"; IconFilename: "{app}\diascope.ico"; AppUserModelID: "io.github.novakr12.Diascope"
Name: "{autodesktop}\Diascope"; Filename: "{app}\diascope.exe"; IconFilename: "{app}\diascope.ico"; Tasks: desktopicon; AppUserModelID: "io.github.novakr12.Diascope"

[Run]
Filename: "{app}\diascope.exe"; Description: "Launch Diascope"; Flags: nowait postinstall skipifsilent
