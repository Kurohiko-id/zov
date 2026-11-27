; Installer Zov (Inno Setup 6). Mode semua pengguna (bawaan) atau per pengguna (dialog saat setup).
; Build:  ISCC /DMyAppVersion=0.1.0 /DExePath=<path\ke\zov.exe> installer\zov.iss
; Hasil:  installer\Output\Zov-Setup-<versi>.exe
;
; Autostart diatur app sendiri (nilai Run "Zov"); installer hanya membersihkannya saat uninstall.
; %APPDATA%\Zov (config, log) sengaja tidak dihapus.

#ifndef MyAppVersion
  #define MyAppVersion "0.0.0"
#endif
#ifndef ExePath
  #define ExePath "..\target\release\zov.exe"
#endif

#define MyAppName "Zov"
#define MyAppExeName "zov.exe"
#define MyAppURL "https://kurohiko.id"
#define AppGuid "{FD897F36-27D5-4AF2-964A-FE23307083F3}"

[Setup]
AppId={{FD897F36-27D5-4AF2-964A-FE23307083F3}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher=Kurohiko
AppPublisherURL={#MyAppURL}
DefaultDirName={autopf}\Zov
DisableDirPage=auto
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
UsePreviousPrivileges=no
ShowLanguageDialog=yes
SetupIconFile=..\assets\zov.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2
SolidCompression=yes
OutputDir=Output
OutputBaseFilename=Zov-Setup-{#MyAppVersion}
WizardStyle=modern
WizardImageFile=art\side-100.png,art\side-125.png,art\side-150.png,art\side-175.png,art\side-200.png,art\side-250.png,art\side-300.png
WizardSmallImageFile=art\small-100.png,art\small-125.png,art\small-150.png,art\small-175.png,art\small-200.png,art\small-250.png,art\small-300.png
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; Bahasa ditulis ke HKA: HKLM di mode semua pengguna (HKCU di sana milik akun yang menaikkan hak,
; bisa akun admin lain), HKCU di mode per pengguna. App membaca HKLM dulu kalau exe di Program Files.
UsedUserAreasWarning=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "indonesian"; MessagesFile: "Indonesian.isl"

[Messages]
english.PrivilegesRequiredOverrideText1=Choose "Install for all users" to also add the Windows Firewall rule that lets other PCs on your network reach Zov, and to let the talk key work in games or OBS running as administrator (turn it on in Settings).%n%nChoose "Install for me only" if you don't have an administrator account (Windows will ask about the firewall itself the first time Zov runs).
indonesian.PrivilegesRequiredOverrideText1=Pilih "Pasang untuk semua pengguna" supaya aturan Windows Firewall ikut ditambahkan, jadi PC lain di jaringan bisa menjangkau Zov, dan supaya tombol bicara bisa jalan di game atau OBS yang jalan sebagai administrator (nyalakan di Settings).%n%nPilih "Pasang untuk saya saja" kalau tidak punya akun administrator (Windows akan bertanya soal firewall sendiri saat Zov pertama jalan).

[CustomMessages]
english.DesktopIcon=Create a &desktop shortcut
indonesian.DesktopIcon=Buat pintasan di &desktop
english.SettingsIcon=Settings
indonesian.SettingsIcon=Pengaturan
english.BtnSupport=Support the developer at kurohiko.id
indonesian.BtnSupport=Dukung developer di kurohiko.id
english.BtnKofi=Buy me a coffee on Ko-fi
indonesian.BtnKofi=Traktir kopi di Ko-fi
english.BtnTopup=Top up your games at KurohikoTopUp.com
indonesian.BtnTopup=Top up game kamu di KurohikoTopUp.com

[Tasks]
Name: "desktopicon"; Description: "{cm:DesktopIcon}"; Flags: unchecked

[Files]
Source: "{#ExePath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "art\support-*.png"; Flags: dontcopy
Source: "art\kofi-*.png"; Flags: dontcopy
Source: "art\topup-*.png"; Flags: dontcopy

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autoprograms}\{#MyAppName} {cm:SettingsIcon}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "settings"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Bahasa installer menjadi bahasa app (config `bahasa: otomatis` membacanya).
Root: HKA; Subkey: "Software\Zov"; ValueType: string; ValueName: "Bahasa"; ValueData: "{code:LangCode}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[UninstallDelete]
; Sisa installer update dari mode administrator (ditaruh di folder app, lihat update.rs).
Type: files; Name: "{app}\Zov-Setup-update*.exe"

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent
; Pasang diam-diam dari update di dalam app (/UPDATE): nyalakan Zov lagi setelah selesai.
Filename: "{app}\{#MyAppExeName}"; Flags: nowait runasoriginaluser; Check: IsUpdateRun

[Code]
const
  FwRule = 'Zov';

{ True kalau salah satu parameter /UPDATE (tanpa beda huruf besar/kecil). }
function IsUpdateRun: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/UPDATE') = 0 then Result := True;
end;

function LangCode(Param: String): String;
begin
  if ActiveLanguage = 'indonesian' then Result := 'id' else Result := 'en';
end;

procedure Kill(const Args: String);
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), Args, '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

{ Menutup semua zov.exe (tray, `zov settings`). Tanpa /F dulu supaya sempat keluar rapi. }
procedure StopZov;
begin
  Kill('/IM zov.exe');
  Sleep(1500);
  Kill('/F /IM zov.exe');
end;

{ Aturan firewall hanya untuk mode semua pengguna (butuh admin). Gagal tidak menghentikan apa pun. }
procedure FirewallRun(const Args: String);
var
  Code: Integer;
begin
  if not Exec(ExpandConstant('{sys}\netsh.exe'), Args, '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Log('netsh tidak bisa dijalankan: ' + SysErrorMessage(Code))
  else if Code <> 0 then
    Log('netsh keluar dengan kode ' + IntToStr(Code));
end;

procedure FirewallRemove;
begin
  { Filter program: aturan bernama sama milik user yang menunjuk exe lain tidak ikut terhapus. }
  FirewallRun('advfirewall firewall delete rule name="' + FwRule + '" program="' +
    ExpandConstant('{app}\{#MyAppExeName}') + '"');
end;

procedure FirewallAdd;
begin
  { Hapus dulu supaya pasang ulang tidak menggandakan aturan. }
  FirewallRemove;
  FirewallRun('advfirewall firewall add rule name="' + FwRule + '" dir=in action=allow program="' +
    ExpandConstant('{app}\{#MyAppExeName}') + '" protocol=UDP profile=private');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopZov;
  Result := '';
end;

procedure OpenUrl(const Url: String);
var
  Code: Integer;
begin
  ShellExec('open', Url, '', '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure OpenSupport(Sender: TObject);
begin
  OpenUrl('https://kurohiko.id');
end;

procedure OpenKofi(Sender: TObject);
begin
  OpenUrl('https://ko-fi.com/kurohikoid');
end;

procedure OpenTopUp(Sender: TObject);
begin
  OpenUrl('https://kurohikotopup.com');
end;

{ Memilih PNG tombol yang pas dengan skala tampilan saat ini. }
function ArtSuffix: String;
var
  S: Integer;
begin
  S := ScaleX(100);
  if S <= 100 then Result := '100'
  else if S <= 150 then Result := '150'
  else if S <= 200 then Result := '200'
  else Result := '300';
end;

function AddButton(const Name, Caption: String; Top, W, H: Integer; Handler: TNotifyEvent): TBitmapButton;
var
  F: String;
begin
  F := Name + '-' + LangCode('') + '-' + ArtSuffix + '.png';
  ExtractTemporaryFile(F);
  Result := TBitmapButton.Create(WizardForm);
  Result.Parent := WizardForm.FinishedPage;
  Result.Caption := Caption;
  Result.Hint := Caption;
  Result.PngImage.LoadFromFile(ExpandConstant('{tmp}\') + F);
  Result.Stretch := True;
  Result.Left := WizardForm.FinishedLabel.Left - ScaleX(2);
  Result.Top := Top;
  Result.Width := W;
  Result.Height := H;
  Result.Cursor := crHand;
  Result.OnClick := Handler;
end;

{ Tiga tombol besar di bawah halaman Finish; tidak ada yang terbuka kalau tidak diklik. }
procedure InitializeWizard;
var
  W, H, Bottom, Gap: Integer;
begin
  { TBitmapButton menyisakan margin fokus 2px di sekeliling gambar. }
  W := WizardForm.FinishedPage.Width - WizardForm.FinishedLabel.Left - ScaleX(16) + ScaleX(4);
  H := (W - ScaleX(4)) * 58 div 440 + ScaleY(4);
  Gap := ScaleY(4);
  Bottom := WizardForm.FinishedPage.Height - ScaleY(8);
  WizardForm.RunList.Height := ScaleY(28);
  AddButton('topup', CustomMessage('BtnTopup'), Bottom - H, W, H, @OpenTopUp);
  AddButton('kofi', CustomMessage('BtnKofi'), Bottom - 2 * H - Gap, W, H, @OpenKofi);
  AddButton('support', CustomMessage('BtnSupport'), Bottom - 3 * H - 2 * Gap, W, H, @OpenSupport);
end;

{ Pasang semua pengguna menggantikan salinan per pengguna milik user yang membuka installer,
  supaya Zov tidak terpasang dua kali. HKCU proses ini milik akun yang menaikkan hak (bisa akun
  admin lain), jadi registry dibaca dan uninstaller dijalankan oleh PowerShell sebagai user asli:
  semua jalan dengan hak user itu sendiri, tidak pernah sebagai admin. }
procedure RemovePerUserInstall;
var
  Ps: String;
  Code: Integer;
begin
  { Setup yang sudah elevated sejak awal (update dari mode admin, "Run as administrator") membuat
    "user asli" ikut elevated: berhenti, jangan pernah menjalankan data HKCU sebagai admin. }
  Ps := 'if(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(''Administrators'')){exit 0};' +
    '$u=(Get-ItemProperty -LiteralPath ''HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{#AppGuid}_is1'' -ErrorAction SilentlyContinue).UninstallString;' +
    'if($u){$e=$u.Trim().Trim([char]34);' +
    'if(Test-Path -LiteralPath $e){Start-Process -FilePath $e -ArgumentList ''/VERYSILENT'',''/SUPPRESSMSGBOXES'',''/NORESTART'' -Wait}}';
  try
    if not ExecAsOriginalUser(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
      '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "' + Ps + '"',
      '', SW_HIDE, ewWaitUntilTerminated, Code) then
      Log('Uninstall per pengguna tidak bisa dimulai: ' + SysErrorMessage(Code))
    else if Code <> 0 then
      Log('Uninstall per pengguna keluar dengan kode ' + IntToStr(Code));
  except
    { Dokumentasi: bisa melempar kalau proses Setup awal mati. Pasang tetap lanjut. }
    Log('Uninstall per pengguna gagal: ' + GetExceptionMessage);
  end;
end;

{ Uninstall semua pengguna: hapus nilai Run `Zov` di akun mana pun yang sedang login (HKU) yang
  menunjuk exe ini. HKCU proses ini bisa milik akun admin lain. Akun yang tidak login tidak
  terbaca; nilainya tertinggal menunjuk exe yang sudah hilang (Windows melewatinya). }
procedure RemoveRunValues;
var
  Sids: TArrayOfString;
  I: Integer;
  Key, V, Exe: String;
begin
  Exe := Lowercase(ExpandConstant('{app}\{#MyAppExeName}'));
  if not RegGetSubkeyNames(HKU, '', Sids) then Exit;
  for I := 0 to GetArrayLength(Sids) - 1 do
  begin
    Key := Sids[I] + '\Software\Microsoft\Windows\CurrentVersion\Run';
    if RegQueryStringValue(HKU, Key, 'Zov', V) and (Pos(Exe, Lowercase(V)) > 0) then
      RegDeleteValue(HKU, Key, 'Zov');
  end;
end;

{ Uninstall semua pengguna: hapus task mode administrator milik semua akun (`\Zov Admin - *`),
  bukan hanya akun yang menjalankan uninstall. }
procedure RemoveAdminTasks;
var
  Res: TExecOutput;
  I, Code: Integer;
  Line, Name: String;
begin
  { Gagal atau tidak didukung di uninstall: uninstall tetap jalan; task basi gagal sendiri karena
    exe sudah hilang. }
  try
    if not ExecAndCaptureOutput(ExpandConstant('{sys}\schtasks.exe'), '/Query /FO CSV /NH', '',
      SW_SHOWNORMAL, ewWaitUntilTerminated, Code, Res) then Exit;
  except
    Log('Daftar task tidak terbaca: ' + GetExceptionMessage);
    Exit;
  end;
  for I := 0 to GetArrayLength(Res.StdOut) - 1 do
  begin
    Line := Res.StdOut[I];
    { Baris CSV: "\Zov Admin - Budi","N/A","Ready". Nama user tidak bisa memuat kutip. }
    if Pos('"\Zov Admin - ', Line) = 1 then
    begin
      Name := Copy(Line, 2, MaxInt);
      Name := Copy(Name, 1, Pos('"', Name) - 1);
      if Name <> '' then
        Exec(ExpandConstant('{sys}\schtasks.exe'), '/Delete /TN "' + Name + '" /F', '', SW_HIDE,
          ewWaitUntilTerminated, Code);
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssInstall) and IsAdminInstallMode then
    RemovePerUserInstall;
  if (CurStep = ssPostInstall) and IsAdminInstallMode then
    FirewallAdd;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { %APPDATA%\Zov (config, log) sengaja dibiarkan: pasang ulang tetap memakai setelan lama. }
  if CurUninstallStep = usUninstall then
    StopZov;
  if CurUninstallStep = usPostUninstall then
  begin
    if IsAdminInstallMode then
    begin
      RemoveRunValues;
      FirewallRemove;
      RemoveAdminTasks;
    end else
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Zov');
  end;
end;
