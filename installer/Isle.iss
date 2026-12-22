; Установщик Isle (Inno Setup 6). Ставится без прав администратора в %LocalAppData%\Programs\Isle.
#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

[Setup]
AppId={{8F1C2B7A-3E4D-4C5B-9A1F-7E2D6C3B1A90}
AppName=Isle
AppVersion={#MyAppVersion}
AppVerName=Isle {#MyAppVersion}
AppPublisher=Jeredpoi
DefaultDirName={localappdata}\Programs\Isle
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\out
OutputBaseFilename=Isle-Setup
SetupIconFile=..\rust\isle\assets\app.ico
UninstallDisplayIcon={app}\Isle.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
RestartApplications=no

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Запускать Isle вместе с Windows"
Name: "desktop"; Description: "Ярлык Isle на рабочем столе"

[Files]
Source: "..\out\app\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Isle"; Filename: "{app}\Isle.exe"; IconFilename: "{app}\Isle.exe"; Comment: "Isle — чёлка для Windows"
Name: "{autodesktop}\Isle"; Filename: "{app}\Isle.exe"; IconFilename: "{app}\Isle.exe"; Comment: "Isle — чёлка для Windows"; Tasks: desktop

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Isle"; ValueData: """{app}\Isle.exe"""; Tasks: autostart; Flags: uninsdeletevalue; Check: not WizardSilent

[Run]
Filename: "{app}\Isle.exe"; Description: "Запустить Isle"; Flags: nowait postinstall

[UninstallRun]
; сначала по-хорошему: Isle вернёт баннеры уведомлений Windows и допишет файлы
Filename: "{app}\Isle.exe"; Parameters: "--quit"; Flags: runhidden; RunOnceId: "QuitIsle"
Filename: "{sys}\taskkill.exe"; Parameters: "/f /im Isle.exe"; Flags: runhidden; RunOnceId: "KillIsle"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN Isle /F"; Flags: runhidden; RunOnceId: "DelIsleTask"

[Code]
// Прежняя Isle (до 0.4) была на C# и везла с собой .NET: сотни библиотек, которые Rust-версии не нужны.
function OldVersion(): Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\Isle.dll')) and FileExists(ExpandConstant('{app}\Isle.runtimeconfig.json'));
end;

// Перед установкой закрываем все запущенные копии Isle (в том числе «невидимые» старые).
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Exe: String;
begin
  Exe := ExpandConstant('{app}\Isle.exe');
  if FileExists(Exe) and not OldVersion() then
    Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im Isle.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(400);
  Result := '';
end;

procedure DeleteMask(Dir, Mask: String);
var
  F: TFindRec;
begin
  if FindFirst(Dir + '\' + Mask, F) then
  try
    repeat
      if F.Attributes and FILE_ATTRIBUTE_DIRECTORY = 0 then
        DeleteFile(Dir + '\' + F.Name);
    until not FindNext(F);
  finally
    FindClose(F);
  end;
end;

// Убираем прежнюю программу. Только её собственные файлы; данные лежат отдельно, в %AppData%\Isle, их не трогаем.
procedure RemoveOldVersion();
var
  App: String;
  F: TFindRec;
begin
  App := ExpandConstant('{app}');
  // переводы .NET: папки ru, de, zh-Hans… — удаляем, только если после этого пусты
  if FindFirst(App + '\*', F) then
  try
    repeat
      if (F.Attributes and FILE_ATTRIBUTE_DIRECTORY <> 0) and (F.Name <> '.') and (F.Name <> '..') then
      begin
        DeleteMask(App + '\' + F.Name, '*.resources.dll');
        RemoveDir(App + '\' + F.Name);
      end;
    until not FindNext(F);
  finally
    FindClose(F);
  end;
  DeleteFile(App + '\createdump.exe');
  DeleteFile(App + '\Isle.pdb');
  DeleteFile(App + '\Isle.deps.json');
  DeleteMask(App, '*.dll');
  // последним: пока он на месте, прерванную уборку закончит следующая установка
  DeleteFile(App + '\Isle.runtimeconfig.json');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and FileExists(ExpandConstant('{app}\Isle.runtimeconfig.json')) then
    RemoveOldVersion();
end;
