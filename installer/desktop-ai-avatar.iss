; desktop-ai-avatar のインストーラー（Inno Setup 6.7）。作り方は build.ps1。
;
; - ユーザーごとに導入（管理者権限なし）。%LOCALAPPDATA%\Programs\desktop-ai-avatar
; - 本体 2 つ（C ランタイムは exe に組み込み済み）・設定例・README・ライセンス・キャラクターパック（文字だけ）を同梱
; - 音声の聞き取り（whisper.cpp とモデル）は入れるときに公式の配布元からダウンロードし、SHA-256 を確かめる。
;   NVIDIA の GPU があれば CUDA 版、無ければ CPU 版。すでにあれば落とさない
; - 立ち絵・声は同梱しない（各キャラクターの規約で再配布できない）。立ち絵を置いたフォルダを選んでもらい、設定の assets_dir に書く
; - AI のつなぎ先（OpenAI 互換の API の URL とモデル名）を聞いて設定に書く。API キーはここでは聞かない（README の手順でファイルに書く）
; - コード署名はまだしていない（docs/roadmap.md）。配布ページに SHA-256 を載せる

#define AppName "desktop-ai-avatar"
#define AppVer "0.1.0"
#ifndef VcCrtDir
  #error VcCrtDir（Visual C++ ランタイムの再頒布用フォルダ）を /DVcCrtDir=... で渡してください（build.ps1 が渡します）
#endif

; whisper.cpp（公式リリース b5907）と聞き取りのモデル（large-v3-turbo q5_0）
#define WhisperCudaUrl "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-win-cuda-12.4.0-x64.zip"
#define WhisperCudaSha "34f872ce724ca1ff0a4afca481853e5ee74250f8cb22153e499f953562846039"
#define WhisperCpuUrl "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip"
#define WhisperCpuSha "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b"
#define ModelName "ggml-large-v3-turbo-q5_0.bin"
#define ModelUrl "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin"
#define ModelSha "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"

[Setup]
AppId={{E89D47A8-7F15-42F2-A5D0-9E636471DE40}
AppName={#AppName}
AppVersion={#AppVer}
AppPublisher=desktop-ai-avatar contributors
AppPublisherURL=https://github.com/numadog/desktop-ai-avatar
DefaultDirName={localappdata}\Programs\desktop-ai-avatar
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
OutputBaseFilename=desktop-ai-avatar-setup-{#AppVer}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchiveExtraction=full
LicenseFile=..\LICENSE-MIT
; 何を読み、どこへ送るかを入れる前に見せる（SignPath Foundation の条件でもある。docs/signing.md）
InfoBeforeFile=..\PRIVACY.md
; 常駐版が動いていたら閉じてもらう（常駐版の 2 重起動防止と同じ名前）
AppMutex=Local\DesktopAiAvatar-SingleInstance
CloseApplications=yes
UninstallDisplayIcon={app}\desktop-ai-avatar.exe
UninstallDisplayName={#AppName}
SetupLogging=yes

[Languages]
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"

[Tasks]
Name: "stt"; Description: "音声の聞き取り（whisper）を用意する（NVIDIA の GPU がある PC は約 1.3GB、無い PC は約 0.6GB をダウンロード）"; Check: NeedWhisperAny
Name: "autostart"; Description: "Windows の起動時に開始する"; Flags: unchecked
Name: "desktopicon"; Description: "デスクトップにアイコンを作る"; Flags: unchecked

[Files]
Source: "..\target\release\desktop-ai-avatar.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\desktop-ai-avatar-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\config.example.toml"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\PRIVACY.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\*.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion
; キャラクターパック（表情の対応表などの文字だけ。立ち絵・声の素材は入れない）
Source: "..\packs\*"; DestDir: "{app}\packs"; Excludes: "*.psd,*.psb,*.png,*.jpg,*.wav,*.zip,\*\assets,\*\aizuchi,\*\walk-frames"; Flags: recursesubdirs createallsubdirs ignoreversion
; 聞き取り（ダウンロードしたもの。中は Release\whisper-cli.exe など）
Source: "{tmp}\whisper.zip"; DestDir: "{localappdata}\desktop-ai-avatar\whisper\bin"; Flags: external extractarchive recursesubdirs createallsubdirs ignoreversion; Tasks: stt; Check: NeedWhisperBin
Source: "{tmp}\{#ModelName}"; DestDir: "{localappdata}\desktop-ai-avatar\whisper\models"; Flags: external ignoreversion; Tasks: stt; Check: NeedModel
; whisper が使う Visual C++ ランタイム（アプリと同じ場所に置く形。管理者権限が要らない）。Check は付けない（上の zip を展開したあとでは、NeedWhisperBin が偽になるため）
Source: "{#VcCrtDir}\msvcp140.dll"; DestDir: "{localappdata}\desktop-ai-avatar\whisper\bin\Release"; Flags: ignoreversion onlyifdoesntexist; Tasks: stt
Source: "{#VcCrtDir}\vcruntime140.dll"; DestDir: "{localappdata}\desktop-ai-avatar\whisper\bin\Release"; Flags: ignoreversion onlyifdoesntexist; Tasks: stt
Source: "{#VcCrtDir}\vcruntime140_1.dll"; DestDir: "{localappdata}\desktop-ai-avatar\whisper\bin\Release"; Flags: ignoreversion onlyifdoesntexist; Tasks: stt

[Icons]
Name: "{autoprograms}\desktop-ai-avatar"; Filename: "{app}\desktop-ai-avatar.exe"
Name: "{autodesktop}\desktop-ai-avatar"; Filename: "{app}\desktop-ai-avatar.exe"; Tasks: desktopicon

[Registry]
; 常駐版のメニュー「Windows の起動時に開始」と同じ値
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "desktop-ai-avatar"; ValueData: """{app}\desktop-ai-avatar.exe"" --autostart"; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\desktop-ai-avatar.exe"; Description: "desktop-ai-avatar を起動する"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\desktop-ai-avatar\tmp"

[Code]
var
  AssetsPage: TInputDirWizardPage;
  AiPage: TInputQueryWizardPage;
  DownloadPage: TDownloadWizardPage;

{ ---------- 場所と、あるかどうか ---------- }

function WhisperDir: String;
begin
  Result := ExpandConstant('{localappdata}\desktop-ai-avatar\whisper');
end;

function HasNvidiaGpu: Boolean;
begin
  { NVIDIA のドライバーが入っていれば CUDA 版を使う }
  Result := FileExists(ExpandConstant('{sys}\nvcuda.dll'));
end;

function NeedWhisperBin: Boolean;
begin
  Result := not FileExists(WhisperDir + '\bin\Release\whisper-cli.exe');
end;

function NeedModel: Boolean;
begin
  Result := not FileExists(WhisperDir + '\models\{#ModelName}');
end;

function NeedWhisperAny: Boolean;
begin
  Result := NeedWhisperBin or NeedModel;
end;

{ VOICEVOX（ユーザーごとに入れたもの・全員用に入れたもの） }
function HasVoicevox: Boolean;
begin
  Result := FileExists(ExpandConstant('{localappdata}\Programs\VOICEVOX\VOICEVOX.exe'))
    or FileExists(ExpandConstant('{commonpf64}\VOICEVOX\VOICEVOX.exe'));
end;

procedure AddLine(var A: TArrayOfString; const S: String);
begin
  SetArrayLength(A, GetArrayLength(A) + 1);
  A[GetArrayLength(A) - 1] := S;
end;

{ TOML の 1 行の文字列に入れられるか（' と改行は不可。リテラル文字列で書くため） }
function TomlLiteralOk(const S: String): Boolean;
begin
  Result := (Pos('''', S) = 0) and (Pos(#13, S) = 0) and (Pos(#10, S) = 0);
end;

{ ---------- 画面 ---------- }

procedure InitializeWizard;
var
  Default: String;
begin
  AssetsPage := CreateInputDirPage(wpSelectTasks,
    '立ち絵のフォルダ', 'キャラクターの立ち絵を置く場所',
    '各キャラクターの配布元から取得した立ち絵（PSD）を、展開したフォルダごとここに置きます（取り方は README）。' + #13#10 +
    '立ち絵は規約で再配布できないため、インストーラーには入っていません。あとから置いてもかまいません。',
    False, '');
  AssetsPage.Add('');
  Default := ExpandConstant('{userdocs}\desktop-ai-avatar\素材');
  AssetsPage.Values[0] := Default;

  AiPage := CreateInputQueryPage(AssetsPage.ID,
    'AI のつなぎ先', 'OpenAI 互換の API',
    '話し相手の AI の URL です。自分の PC で llama.cpp の llama-server を動かすなら http://127.0.0.1:8080/v1、' +
    'Ollama なら http://127.0.0.1:11434/v1。クラウドの API にすると、会話の中身がその事業者に送られます。' + #13#10 +
    'API キーが要る場合は、README の手順でファイルに書いてください（ここでは聞きません）。');
  AiPage.Add('URL:', False);
  AiPage.Add('モデル名（空ならサーバーの既定。Ollama などは必須）:', False);
  AiPage.Values[0] := 'http://127.0.0.1:8080/v1';

  DownloadPage := CreateDownloadPage('ダウンロード', '音声の聞き取りに使うファイルをダウンロードしています。', nil);
  DownloadPage.ShowBaseNameInsteadOfUrl := True;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Err, U: String;
begin
  Result := True;
  if CurPageID = AssetsPage.ID then begin
    if not TomlLiteralOk(AssetsPage.Values[0]) then begin
      SuppressibleMsgBox('フォルダの名前に '' は使えません。', mbError, MB_OK, IDOK);
      Result := False;
    end;
  end else if CurPageID = AiPage.ID then begin
    U := Lowercase(Trim(AiPage.Values[0]));
    if (Copy(U, 1, 7) <> 'http://') and (Copy(U, 1, 8) <> 'https://') then begin
      SuppressibleMsgBox('URL は http:// か https:// で始めてください。', mbError, MB_OK, IDOK);
      Result := False;
    end else if not TomlLiteralOk(AiPage.Values[0]) or not TomlLiteralOk(AiPage.Values[1]) then begin
      SuppressibleMsgBox('URL とモデル名に '' は使えません。', mbError, MB_OK, IDOK);
      Result := False;
    end;
  end else if CurPageID = wpReady then begin
    if WizardIsTaskSelected('stt') and NeedWhisperAny then begin
      DownloadPage.Clear;
      if NeedWhisperBin then begin
        if HasNvidiaGpu then
          DownloadPage.Add('{#WhisperCudaUrl}', 'whisper.zip', '{#WhisperCudaSha}')
        else
          DownloadPage.Add('{#WhisperCpuUrl}', 'whisper.zip', '{#WhisperCpuSha}');
      end;
      if NeedModel then
        DownloadPage.Add('{#ModelUrl}', '{#ModelName}', '{#ModelSha}');
      DownloadPage.Show;
      try
        try
          DownloadPage.Download; // 一時フォルダに落とし、SHA-256 が合わなければ失敗する
        except
          if DownloadPage.AbortedByUser then
            Log('ダウンロードを取り消しました')
          else begin
            Err := Format('%s: %s', [DownloadPage.LastBaseNameOrUrl, GetExceptionMessage]);
            SuppressibleMsgBox(AddPeriod(Err), mbCriticalError, MB_OK, IDOK);
          end;
          Result := False;
        end;
      finally
        DownloadPage.Hide;
      end;
    end;
  end;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
var
  S: String;
begin
  S := MemoDirInfo + NewLine + NewLine;
  if MemoTasksInfo <> '' then
    S := S + MemoTasksInfo + NewLine + NewLine;
  S := S + 'この PC の状態:' + NewLine;
  if HasVoicevox then
    S := S + Space + 'VOICEVOX: あり（起動しておくと読み上げに使います）' + NewLine
  else
    S := S + Space + 'VOICEVOX: 見つかりません（入れるまでは読み上げなしで使います）' + NewLine;
  if HasNvidiaGpu then
    S := S + Space + 'NVIDIA の GPU: あり（聞き取りは GPU 版）' + NewLine
  else
    S := S + Space + 'NVIDIA の GPU: なし（聞き取りは CPU 版）' + NewLine;
  if not NeedWhisperAny then
    S := S + Space + '聞き取り（whisper）: 用意済み（ダウンロードしません）' + NewLine;
  S := S + Space + '立ち絵のフォルダ: ' + AssetsPage.Values[0] + NewLine;
  S := S + Space + 'AI のつなぎ先: ' + Trim(AiPage.Values[0]);
  if Trim(AiPage.Values[1]) <> '' then
    S := S + '（' + Trim(AiPage.Values[1]) + '）';
  Result := S + NewLine;
end;

{ ---------- 入れたあと ---------- }

{ 設定ファイル（%APPDATA%\desktop-ai-avatar\config.toml）。すでにあれば触らない }
procedure WriteConfig;
var
  Path: String;
  L: TArrayOfString;
begin
  Path := ExpandConstant('{userappdata}\desktop-ai-avatar\config.toml');
  if FileExists(Path) then begin
    Log('設定ファイルはすでにあるので変えません: ' + Path);
    Exit;
  end;
  ForceDirectories(ExtractFileDir(Path));
  ForceDirectories(AssetsPage.Values[0]);
  AddLine(L, '# desktop-ai-avatar の設定（インストーラーが作りました。書き換えてかまいません）');
  AddLine(L, '# 項目の説明: ' + ExpandConstant('{app}\config.example.toml'));
  AddLine(L, '');
  AddLine(L, 'backend = "openai"');
  { パックの立ち絵のパスの %ASSETS% になる（packs\README.md） }
  AddLine(L, 'assets_dir = ''' + AssetsPage.Values[0] + '''');
  AddLine(L, '');
  AddLine(L, '[openai]');
  AddLine(L, 'base_url = ''' + Trim(AiPage.Values[0]) + '''');
  AddLine(L, 'model = ''' + Trim(AiPage.Values[1]) + '''');
  if not SaveStringsToUTF8FileWithoutBOM(Path, L, False) then
    SuppressibleMsgBox('設定ファイルを書けませんでした: ' + Path, mbError, MB_OK, IDOK);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    WriteConfig;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: String;
begin
  if CurUninstallStep = usPostUninstall then begin
    { タスクトレイで入れた自動起動（この場所のアプリを指しているときだけ消す） }
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'desktop-ai-avatar', Data) then
      if Pos(Lowercase(ExpandConstant('{app}')), Lowercase(Data)) > 0 then
        RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'desktop-ai-avatar');
    Data := ExpandConstant('{userappdata}\desktop-ai-avatar');
    if DirExists(Data) then
      if SuppressibleMsgBox('あなたの設定（' + Data + '）も消しますか？' + #13#10 +
        '（つなぎ先やマイクの選択などを覚えているファイルです。API キーのファイルを置いた場合はそれも消えます）',
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
        DelTree(Data, True, True, True);
    { 覚えたこと（記憶・出来事の記録・動作の記録）と、聞き取りのモデル }
    Data := ExpandConstant('{localappdata}\desktop-ai-avatar');
    if DirExists(Data) then
      if SuppressibleMsgBox('覚えたことと動作の記録、聞き取りのモデル（' + Data + '）も消しますか？',
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
        DelTree(Data, True, True, True);
  end;
end;
