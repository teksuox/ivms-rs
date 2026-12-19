; Instalador de ivms-web para Windows (Inno Setup 6).
; Pregunta los datos del NVR una sola vez y guarda la contraseña cifrada
; con DPAPI en la cuenta del usuario que instala. También pide una contraseña
; del panel (independiente de la del NVR) que se guarda como hash Argon2id.

#define MyAppName "ivms-web"
#define MyAppVersion "0.2.0"
#define MyAppPublisher "ivms-rs"
#define MyAppExeName "ivms-web.exe"
#define MyDataDir "{localappdata}\ivms-web"

[Setup]
AppId={{7B0A9C0E-5F5B-4C2A-9D6E-2F7A1C3B8D41}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\Programs\ivms-web
DefaultGroupName=ivms-web
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist\windows
OutputBaseFilename=ivms-web-setup-{#MyAppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\..\ivms-web\src\assets\ivms-web.ico
SetupLogging=yes
CloseApplications=yes
RestartApplications=no
UninstallDisplayIcon={app}\{#MyAppExeName}
VersionInfoVersion={#MyAppVersion}.0
VersionInfoProductName={#MyAppName}
VersionInfoDescription=Instalador de ivms-web
MinVersion=10.0

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "startup"; Description: "Iniciar ivms-web al iniciar sesión"; GroupDescription: "Arranque automático:"
Name: "desktopicon"; Description: "Crear un acceso directo en el escritorio"; GroupDescription: "Accesos directos:"; Flags: unchecked

[Files]
Source: "..\..\target\release\ivms-web.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\ivms-web\src\assets\ivms-web.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\tools\go2rtc\go2rtc_windows_amd64.exe"; DestDir: "{app}"; DestName: "go2rtc.exe"; Flags: ignoreversion
Source: "..\..\..\tools\vision\onnxruntime.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\tools\vision\yolox_nano.onnx"; DestDir: "{app}\assets\vision"; Flags: ignoreversion
Source: "..\..\..\tools\vision\LICENSE-YOLOX.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\tools\vision\LICENSE-onnxruntime.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "LEEME.txt"; DestDir: "{app}"; Flags: ignoreversion isreadme
Source: "..\..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\..\CREDITS.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\tools\go2rtc\LICENSE"; DestDir: "{app}"; DestName: "LICENSE-go2rtc.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\ivms-web"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--config ""{#MyDataDir}\config.json"""; WorkingDir: "{#MyDataDir}"; IconFilename: "{app}\ivms-web.ico"
Name: "{group}\Desinstalar ivms-web"; Filename: "{uninstallexe}"
Name: "{userdesktop}\ivms-web"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--config ""{#MyDataDir}\config.json"""; WorkingDir: "{#MyDataDir}"; IconFilename: "{app}\ivms-web.ico"; Tasks: desktopicon
Name: "{userstartup}\ivms-web"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--config ""{#MyDataDir}\config.json"""; WorkingDir: "{#MyDataDir}"; IconFilename: "{app}\ivms-web.ico"; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExeName}"; Parameters: "--config ""{#MyDataDir}\config.json"""; WorkingDir: "{#MyDataDir}"; Description: "Abrir ivms-web ahora"; Flags: nowait postinstall skipifsilent

[Code]
var
  ConnPage: TInputQueryWizardPage;

function CredentialsDir: String;
begin
  Result := ExpandConstant('{#MyDataDir}');
end;

function CredentialsFile: String;
begin
  Result := CredentialsDir + '\credentials.dat';
end;

function AuthFile: String;
begin
  Result := CredentialsDir + '\auth.json';
end;

function JsonEscape(S: String): String;
var
  I: Integer;
  C: Char;
begin
  Result := '';
  for I := 1 to Length(S) do
  begin
    C := S[I];
    if C = '\' then
      Result := Result + '\\'
    else if C = '"' then
      Result := Result + '\"'
    else if C = #9 then
      Result := Result + '\t'
    else if C = #10 then
      Result := Result + '\n'
    else if C = #13 then
      Result := Result + '\r'
    else
      Result := Result + C;
  end;
end;

function PortOr(S: String; Def: Integer): Integer;
var
  N: Integer;
begin
  N := StrToIntDef(Trim(S), -1);
  if (N >= 1) and (N <= 65535) then
    Result := N
  else
    Result := Def;
end;

function InitValue(ParamName, IniKey, Def: String): String;
var
  P, Ini: String;
begin
  P := ExpandConstant('{param:' + ParamName + '|}');
  if P <> '' then
  begin
    Result := P;
    Exit;
  end;

  Ini := CredentialsDir + '\setup.ini';
  if FileExists(Ini) then
  begin
    Result := GetIniString('nvr', IniKey, Def, Ini);
    if Result = '' then
      Result := Def;
  end
  else
    Result := Def;
end;

procedure InitializeWizard;
begin
  ConnPage := CreateInputQueryPage(wpSelectTasks,
    'Equipo NVR y acceso al panel',
    'Datos de conexión y contraseña del panel',
    'Introduce los datos del NVR una sola vez. La contraseña del NVR se ' +
    'guardará cifrada con tu cuenta de Windows y no se volverá a pedir. ' +
    'La contraseña del panel es distinta: protege el dashboard y se guarda ' +
    'como hash. En una actualización, deja ambas en blanco para conservarlas.');
  ConnPage.Add('IP o nombre del equipo:', False);
  ConnPage.Add('Puerto HTTP (normalmente 80):', False);
  ConnPage.Add('Usuario:', False);
  ConnPage.Add('Contraseña del NVR:', True);
  ConnPage.Add('Puerto del dashboard:', False);
  ConnPage.Add('Contraseña del panel (mín. 8):', True);
  ConnPage.Add('Repite la contraseña del panel:', True);

  ConnPage.Values[0] := InitValue('HOST', 'host', '192.168.1.64');
  ConnPage.Values[1] := InitValue('NVRPORT', 'port', '80');
  ConnPage.Values[2] := InitValue('USER', 'user', 'admin');
  ConnPage.Values[3] := '';
  ConnPage.Values[4] := InitValue('WEBPORT', 'webport', '8099');
  ConnPage.Values[5] := '';
  ConnPage.Values[6] := '';
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if CurPageID <> ConnPage.ID then
    Exit;

  if Trim(ConnPage.Values[0]) = '' then
  begin
    MsgBox('Escribe la IP o el nombre del NVR.', mbError, MB_OK);
    Result := False;
    Exit;
  end;

  if (StrToIntDef(Trim(ConnPage.Values[1]), -1) < 1) or
     (StrToIntDef(Trim(ConnPage.Values[1]), -1) > 65535) then
  begin
    MsgBox('El puerto HTTP no es válido.', mbError, MB_OK);
    Result := False;
    Exit;
  end;

  if Trim(ConnPage.Values[2]) = '' then
  begin
    MsgBox('Escribe el usuario del NVR.', mbError, MB_OK);
    Result := False;
    Exit;
  end;

  if (ConnPage.Values[3] = '') and (not FileExists(CredentialsFile)) and
     (ExpandConstant('{param:PASSWORD_FILE|}') = '') and (not WizardSilent) then
  begin
    MsgBox('Escribe la contraseña del NVR.', mbError, MB_OK);
    Result := False;
    Exit;
  end;

  if (StrToIntDef(Trim(ConnPage.Values[4]), -1) < 1) or
     (StrToIntDef(Trim(ConnPage.Values[4]), -1) > 65535) then
  begin
    MsgBox('El puerto del dashboard no es válido.', mbError, MB_OK);
    Result := False;
    Exit;
  end;

  if (ConnPage.Values[5] <> '') or (ConnPage.Values[6] <> '') then
  begin
    if Length(ConnPage.Values[5]) < 8 then
    begin
      MsgBox('La contraseña del panel debe tener al menos 8 caracteres.',
        mbError, MB_OK);
      Result := False;
      Exit;
    end;
    if ConnPage.Values[5] <> ConnPage.Values[6] then
    begin
      MsgBox('Las dos contraseñas del panel no coinciden.', mbError, MB_OK);
      Result := False;
      Exit;
    end;
  end
  else if (not FileExists(AuthFile)) and
          (ExpandConstant('{param:PANEL_PASSWORD_FILE|}') = '') and
          (not WizardSilent) then
  begin
    MsgBox('Escribe la contraseña del panel (al menos 8 caracteres). ' +
      'Es la que se pedirá al abrir el dashboard y es distinta de la del NVR.',
      mbError, MB_OK);
    Result := False;
    Exit;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Dir, Cfg, Ini, PwFile, CredFile, Pw, PwParam, Json: String;
  PanelPw, PanelParam, PanelFile: String;
  PwAnsi, PanelAnsi: AnsiString;
  Code: Integer;
begin
  if CurStep <> ssPostInstall then
    Exit;

  Dir := CredentialsDir;
  ForceDirectories(Dir);
  Cfg := Dir + '\config.json';
  CredFile := CredentialsFile;

  Json := '{' +
    '"host":"' + JsonEscape(Trim(ConnPage.Values[0])) + '",' +
    '"port":' + IntToStr(PortOr(ConnPage.Values[1], 80)) + ',' +
    '"user":"' + JsonEscape(Trim(ConnPage.Values[2])) + '",' +
    '"webPort":' + IntToStr(PortOr(ConnPage.Values[4], 8099)) + ',' +
    '"listen":"127.0.0.1"' +
    '}';
  SaveStringToFile(Cfg, Json, False);

  Ini := '[nvr]' + #13#10 +
    'host=' + Trim(ConnPage.Values[0]) + #13#10 +
    'port=' + IntToStr(PortOr(ConnPage.Values[1], 80)) + #13#10 +
    'user=' + Trim(ConnPage.Values[2]) + #13#10 +
    'webport=' + IntToStr(PortOr(ConnPage.Values[4], 8099)) + #13#10;
  SaveStringToFile(Dir + '\setup.ini', Ini, False);

  Pw := ConnPage.Values[3];
  if Pw = '' then
  begin
    PwParam := ExpandConstant('{param:PASSWORD_FILE|}');
    if PwParam <> '' then
    begin
      if LoadStringFromFile(PwParam, PwAnsi) then
      begin
        Pw := PwAnsi;
        StringChangeEx(Pw, #13, '', True);
        StringChangeEx(Pw, #10, '', True);
      end
      else
        Pw := '';
    end;
  end;

  if Pw <> '' then
  begin
    PwFile := ExpandConstant('{tmp}') + '\ivms-web-password.txt';
    SaveStringToFile(PwFile, Pw, False);
    if (not Exec(ExpandConstant('{app}\ivms-web.exe'),
      '--save-credentials --password-from "' + PwFile +
      '" --credentials "' + CredFile + '"',
      Dir, SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      MsgBox('No se pudo guardar la contraseña cifrada. ' +
        'Vuelve a ejecutar el instalador o configura ivms-web --save-credentials.',
        mbError, MB_OK);
    DeleteFile(PwFile);
  end
  else if not FileExists(CredFile) then
    MsgBox('No se guardó ninguna contraseña: ivms-web no arrancará hasta que la configures.',
      mbInformation, MB_OK);

  // Contraseña del panel: hash Argon2id en auth.json. Es independiente de la
  // del NVR y es la que se pide al abrir el dashboard.
  PanelPw := ConnPage.Values[5];
  if PanelPw = '' then
  begin
    PanelParam := ExpandConstant('{param:PANEL_PASSWORD_FILE|}');
    if PanelParam <> '' then
    begin
      if LoadStringFromFile(PanelParam, PanelAnsi) then
      begin
        PanelPw := PanelAnsi;
        StringChangeEx(PanelPw, #13, '', True);
        StringChangeEx(PanelPw, #10, '', True);
      end
      else
        PanelPw := '';
    end;
  end;

  if PanelPw <> '' then
  begin
    PanelFile := ExpandConstant('{tmp}') + '\ivms-web-panel.txt';
    SaveStringToFile(PanelFile, PanelPw, False);
    if (not Exec(ExpandConstant('{app}\ivms-web.exe'),
      '--set-panel-password --password-from "' + PanelFile +
      '" --auth "' + AuthFile + '"',
      Dir, SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      MsgBox('No se pudo guardar la contraseña del panel (mínimo 8 caracteres). ' +
        'Puedes definirla con: ivms-web.exe --set-panel-password',
        mbError, MB_OK);
    DeleteFile(PanelFile);
  end
  else if not FileExists(AuthFile) then
    MsgBox('No se guardó la contraseña del panel: la primera vez que abras ' +
      'ivms-web te pedirá crearla.', mbInformation, MB_OK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Dir: String;
begin
  if CurUninstallStep <> usUninstall then
    Exit;

  // En modo silencioso se conservan los datos por si se reinstala.
  if UninstallSilent then
    Exit;

  Dir := CredentialsDir;
  if MsgBox('¿Borrar también la configuración y la contraseña guardada?' + #13#10 +
    Dir, mbConfirmation, MB_YESNO) = IDYES then
    DelTree(Dir, True, True, True);
end;
