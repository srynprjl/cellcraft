; Inno Setup script for CellCraft. Build the bundle first:
;   powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1
; then compile this file with Inno Setup 6 (iscc cellcraft.iss).

#define AppName "CellCraft"
#define AppVersion "0.1.0"
#define AppExe "cellcraft.exe"

[Setup]
AppId={{7C1D2F1E-5B3A-4F2E-9C1A-0B6E2D5A4C31}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=CellCraft authors
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
UninstallDisplayIcon={app}\{#AppExe}
OutputDir=dist
OutputBaseFilename=CellCraft-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible

[Files]
Source: "dist\CellCraft\*"; DestDir: "{app}"; Flags: recursesubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional icons:"

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent
