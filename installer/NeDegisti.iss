; Kurulum programı. Derlemek için (Inno Setup 6):
;   cargo build --release
;   ISCC.exe installer\NeDegisti.iss
#define Surum "0.1.1"

[Setup]
AppId={{7B0C8E2A-4F53-4C1E-9A6D-2E8B5D1F9A34}
AppName=Ne Değişti
AppVersion={#Surum}
AppPublisher=umutlab
AppPublisherURL=https://github.com/umutlab/ne-degisti
AppUpdatesURL=https://github.com/umutlab/ne-degisti/releases/latest
; Yönetici izni istemez; yalnızca kuran kullanıcıya kurulur.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Ne Degisti
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
SetupIconFile=..\assets\simge.ico
UninstallDisplayIcon={app}\NeDegisti.exe
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
OutputDir=..\target\installer
OutputBaseFilename=NeDegisti-{#Surum}-kurulum

[Languages]
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"

[Tasks]
Name: "masaustu"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\ne-degisti.exe"; DestDir: "{app}"; DestName: "NeDegisti.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\Ne Değişti"; Filename: "{app}\NeDegisti.exe"
Name: "{autodesktop}\Ne Değişti"; Filename: "{app}\NeDegisti.exe"; Tasks: masaustu

[Run]
Filename: "{app}\NeDegisti.exe"; Description: "{cm:LaunchProgram,Ne Değişti}"; Flags: nowait postinstall skipifsilent
