; Arke Pilot Windows Installer (Inno Setup 6.6+ / 6.7.4+)
;
; Usage:
;   iscc /DAppVersion=0.12.1 /DSourceExe=..\target\release\arke-pilot.exe /O..\dist installer\arke-pilot.iss

#ifndef AppVersion
  #define AppVersion "0.12.1"
#endif
#ifndef SourceExe
  #error Pass /DSourceExe=<path to arke-pilot.exe>
#endif

[Setup]
AppId={{8D6B2A14-3C7F-4D59-9B01-74E6A8F92C10}
AppName=Arke Pilot
AppVersion={#AppVersion}
AppVerName=Arke Pilot {#AppVersion}
AppPublisher=Arke Pilot Contributors
AppLicenseFile=..\LICENSE
VersionInfoVersion={#Copy(AppVersion, 1, Pos("-", AppVersion + "-") - 1)}
VersionInfoProductName=Arke Pilot
VersionInfoDescription=Arke Pilot Setup
DefaultDirName=D:\ruanjian\ArkePilot
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputBaseFilename=arke-pilot-{#AppVersion}-windows-x64-setup
SetupIconFile=..\crates\pilot\assets\brand\pilot.ico
UninstallDisplayIcon={app}\arke-pilot.exe
UninstallDisplayName=Arke Pilot
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
CloseApplications=force
CloseApplicationsFilter=arke-pilot.exe
RestartApplications=no

#define ZhCn FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
#define ZhTw FileExists(CompilerPath + "Languages\ChineseTraditional.isl")

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if ZhCn
Name: "zhcn"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif
#if ZhTw
Name: "zhtw"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "arke-pilot.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\crates\pilot\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Arke Pilot"; Filename: "{app}\arke-pilot.exe"; IconFilename: "{app}\arke-pilot.exe"
Name: "{autodesktop}\Arke Pilot"; Filename: "{app}\arke-pilot.exe"; IconFilename: "{app}\arke-pilot.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\arke-pilot.exe"; Description: "{cm:LaunchProgram,Arke Pilot}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\arke-pilot.exe"; Parameters: "--restore-explorer"; Flags: runhidden; RunOnceId: "RestoreExplorer"
