# AI への手順書

このリポジトリは、Windows 11 のデスクトップにキャラクターを常駐させ、利用者の AI と話せるようにするアプリです（Rust）。
利用者に頼まれたことに合わせて読むところを選んでください。

- 「セットアップして」→ [セットアップ](#セットアップ)
- 「話し方を変えて」「キャラを足して」→ [人格を作る](#4-人格と掛け合いを作る)・[packs/README.md](packs/README.md)
- 「立ち絵の大きさを変えて」→ 右クリックの「立ち絵の大きさ」を案内する。設定に書くなら `[avatar.sizes]`（キャラの id = %。右クリックで選んだ大きさがあれば、そちらが優先）
- 「動かない」→ [うまくいかないとき](#うまくいかないとき)
- コードを直す → [開発](#開発)

利用者とは日本語で話し、専門用語には短い説明を添えてください。

## 約束

1. **API キーを受け取らない。** チャットに貼ってもらわず、キーのファイルの中身も読まない・表示しない。利用者が `setup.ps1 -ApiKey` か、アプリの設定の画面で自分で入れる。
2. **立ち絵・声の素材を git に入れない、ほかへ送らない。** 素材から作った画像・スクリーンショットも同じ（再配布が禁止されているため）。
3. **ダウンロード・インストール・削除の前に、何を・どこから・どのくらいの大きさかを伝えて、了承をもらう。**
4. **規約への同意・アカウント作成・支払いは、利用者が自分で行う。** ページの場所を案内して待つ。
5. 利用者の設定は `my\` に作る（git には入らない）。`config.example.toml` や `packs\` の中は書き換えない。

## セットアップ

できあがりは、手順 6 のあとの `desktop-ai-avatar-cli --doctor` の NG が 0 件で、アプリを起動してキャラクターと話せることです。

流れ: 聞く → 道具 → 設定 → 人格 → 診断 → 利用者が `setup.ps1` を実行 → 起動して確かめる。

入れ方は 2 つあり、利用者に選んでもらいます。アプリの中身は同じです。

- **ポータブル版**: 選んだフォルダ 1 つに全部まとめる。設定・記録・立ち絵の既定の場所は、その中の `data\`。レジストリとスタートメニューには何も書かない。やめるときはフォルダを消す
- **インストーラー版と同じ場所**: `%LOCALAPPDATA%\Programs\desktop-ai-avatar` に入れ、設定は `%APPDATA%\desktop-ai-avatar`、記録は `%LOCALAPPDATA%\desktop-ai-avatar`。スタートメニューに登録する

下の説明の「設定のフォルダ」「記録のフォルダ」は、この場所（ポータブル版はどちらも `data\`）のことです。

`%APPDATA%`・`%LOCALAPPDATA%` へは AI が直接書かず、`setup.ps1` を**利用者自身の PowerShell で**実行してもらいます
（AI のアプリによっては、そこへ書いたファイルがほかのアプリから見えません）。

### 1. 先に聞く

まず自分で調べます（どれも読むだけです。つながらない・見つからないものは「無い」と読みます）。

```powershell
nvidia-smi --query-gpu=name,memory.total --format=csv                          # GPU とそのメモリ
(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB               # メモリ
cargo --version
& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath   # C++ のビルド道具（場所が出れば入っている）
Get-ChildItem "$env:APPDATA\voicevox\vvpp-engines\*\run.exe"                      # VOICEVOX の音声エンジン
foreach ($p in 8080, 11434, 1234) { try { "$p : " + (Invoke-RestMethod "http://127.0.0.1:$p/v1/models" -TimeoutSec 3).data.id } catch { "$p : 無い" } }   # llama-server・Ollama・LM Studio
Get-ChildItem "$env:USERPROFILE\Documents\desktop-ai-avatar\素材" -Recurse -Filter *.psd   # 立ち絵
```

そのうえで、分からないことだけを 1 回にまとめて聞きます。AI が動いていたら、モデル名を伝えて、それを使うかを確かめます（利用者が先に別の AI を指定していれば、聞かなくてかまいません）。

| 聞くこと | 決まること | 答えが無いとき |
|---|---|---|
| 入れ方: ポータブル版（フォルダ 1 つにまとめる）か、インストーラー版と同じ場所か。ポータブル版なら置くフォルダ | `setup.ps1 -Portable <フォルダ>` | インストーラー版と同じ場所 |
| AI は何を使うか: ①契約している商用モデル ②この PC のローカル AI ③別の PC の AI サーバー | `[openai]`（[docs/connect-ai.md](docs/connect-ai.md)） | 動いているローカル AI があればそれ |
| 誰と話したいか（デモは冥鳴ひまり・春日部つむぎ。2 人でも 1 人でもよい） | `mode` | 2 人（`duo`） |
| 立ち絵の PSD を持っているか、どこにあるか | `assets_dir` | 配布元を案内する（手順 2） |
| 何と呼ばれたいか、どんな話し方・関係がよいか | `my\persona\` | 書かない（汎用の話し方になる） |
| 声で話しかけるか（聞き取りに 0.6〜1.3GB のダウンロード） | `setup.ps1 -Stt` | 使わない |
| 任意の機能: 画面を歩き回る、通知の読み上げ、Steam のフレンド、天気・ニュースの話題 | `[avatar.walk]` `[notify]` `[steam]` `[location]` `[local] news_feeds` | 使わない（既定はどれもオフ） |

①では、サブスクリプションに付く API クレジットの受け取りとキーの作成が要ります。どちらも利用者がブラウザで行うので、
済んでいるかを聞き、まだなら [docs/connect-ai.md](docs/connect-ai.md) のそのプランの手順を案内します。

①を選んだとき・通知や Steam を入れるときは、何がどこへ送られるかを [PRIVACY.md](PRIVACY.md) から短く伝えます。

### 2. 道具をそろえる

| もの | 確かめ方 | 無ければ（了承をもらってから） |
|---|---|---|
| Rust | `cargo --version` | `winget install Rustlang.Rustup` |
| C++ のビルド道具（数 GB） | `vswhere` で `Microsoft.VisualStudio.Component.VC.Tools.x86.x64` | `winget install Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| VOICEVOX（声） | `%APPDATA%\voicevox\vvpp-engines\*\run.exe` があるか | 利用者が[公式サイト](https://voicevox.hiroshiba.jp/)から入れて、一度だけ起動する（音声エンジンが用意される）。そのあとはアプリが窓なしで起動する |
| 立ち絵 | 素材フォルダの決まった場所に PSD があるか | 利用者が [docs/characters.md](docs/characters.md) の配布元で条件を読んで取得する |
| AI | `/v1/models` が返る | [docs/connect-ai.md](docs/connect-ai.md) の手順 |

このあとの `cargo run`（手順 4・5）と `setup.ps1` は、部品（クレート）を crates.io から取得してビルドします。初回はそれぞれ数分かかり、
このリポジトリの `target\` は約 2GB になります。始める前に利用者に伝えて、了承をもらいます。

素材フォルダの既定は `%USERPROFILE%\Documents\desktop-ai-avatar\素材` です（「書類」を OneDrive に移していても、この場所を見ます）。ポータブル版では、アプリのフォルダの `data\素材` です。
ポータブル版の `data\素材` は `setup.ps1` を実行するとできるので、先に置くなら AI がそのフォルダを作ります。手順 5 の診断はまだアプリのフォルダを知らないので、
ポータブル版で既定の場所を使うときは、診断の前に `$env:DESKTOP_AI_AVATAR_ASSETS = '<フォルダ>\data\素材'` を実行しておきます。
別の場所にあるなら、写さずに `assets_dir` でその場所を指せます。どちらでも、中の置き方は同じです:

```
素材\冥鳴立ち素材\himari.psd
素材\春日部立ち素材\tsumugi.psd
```

ダウンロードした zip は利用者が展開します。PSD の名前が違うときは、上の場所へ写してこの名前にします。
立ち絵がまだ無くても先へ進めます。無いキャラは立ち絵なしで、声と文字だけで話します（診断では NG になります）。

### 3. 設定を作る

このリポジトリの直下に `my\` を作り（`New-Item -ItemType Directory -Force my`）、`my\config.toml` に、**既定から変える項目だけ**を書きます。項目と既定値は [config.example.toml](config.example.toml)、商用モデルの `[openai]` の書き方は [docs/connect-ai.md](docs/connect-ai.md)。
例（ローカル AI、立ち絵は別の場所、歩き回る、声では話しかけない）:

```toml
mode = "duo"            # 全員。1 人だけならキャラの id（"himari" など）
assets_dir = 'D:\立ち絵'

[openai]
base_url = "http://127.0.0.1:8080/v1"
model = ""              # Ollama など、モデル名が要る相手なら書く

[avatar.walk]
enabled = true

[stt]
enabled = false
```

- `assets_dir` は、アプリを入れたあともその場所を見続けます。消えたり動いたりしない場所にします。
- パスは `'C:\...'` のように `'` で囲みます（`"` だと `\` が特別な意味になります）。
- 最上位の項目（`mode`・`assets_dir` など）は、最初の `[表]` より上に書きます。
- 相対パスは、設定ファイルのあるフォルダから見ます（`%APPDATA%` のような書き方は使えません）。
- 商用モデルなら、`api_key_file = 'openai_api_key.txt'` と書きます。ファイルは、あとで利用者が `setup.ps1 -ApiKey` で設定のフォルダに作ります。

### 4. 人格と掛け合いを作る

人格を書かなくても、どのキャラにも合う汎用の話し方で動きます。書くときは、ひな形を写して埋めます。

```powershell
New-Item -ItemType Directory -Force my\persona
Copy-Item packs\persona-template\common.md my\persona\common.md
Copy-Item packs\persona-template\character.md my\persona\himari.md
```

- 文書とひな形は UTF-8 です。PowerShell で中身を読むときは `Get-Content -Encoding UTF8` を使います。
- 1 人だけのときは、`common.md` の「キャラクターどうしの関係」は要りません。
- ファイル名はキャラの id（`packs\` のフォルダ名）。`common.md` は全員に共通の設定（呼び方・関係・避けてほしいこと）です。
- 利用者の答えから埋めます。答えに無い項目は空のまま残すか、行ごと消します（空の項目は AI に渡りません）。
- セリフの見本は AI が案を書いてかまいません。できたものを利用者に見せて、直したい所を聞きます。
- 公式の設定がある人物なら、利用者の指定、公式サイトの紹介の順に合わせます。見つからない設定は作りません。規約は [docs/characters.md](docs/characters.md)。
- 1 人 1000 字くらいまで。口癖には「たまに」など使う頻度を書き、セリフの見本は 3〜5 個にします。
- 2 人以上なら、口調と役回りがはっきり分かれるようにします。
- 決まり（分からないことは分からないと言う、など）と返事の形は、アプリが足すので書きません。

書き方の例（架空のキャラ）:

```markdown
## どんな人か
のんびりした読書家。慎重だが、好きな本の話になると早口になる。

## 話し方
- 一人称: ぼく
- ユーザーの呼び方: きみ
- 口調: くだけた話し言葉。静かで短め
- 語尾や口癖（使う頻度も）: 「〜かな」をたまに

## 会話での立ち位置
- 掛け合いでの役回り: 落ち着いた聞き役。ときどき鋭いことを言う

## セリフの見本
- おかえり。お茶、飲むかな。
- えっ、それ続きが出たの？ ちょっと待って、どこまで読んだか確かめる。
```

できたら、AI に渡る文を読んで、利用者の希望と合っているかを見ます。

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
cargo run -q --bin desktop-ai-avatar-cli -- --config my\config.toml --show-prompt
cargo run -q --bin desktop-ai-avatar-cli -- --config my\config.toml --no-avatar --no-voice --once "今日は疲れたよ"
```

口調が合わないときは、決まりを増やすより、セリフの見本を直すほうが効きます。

### 5. 診断する

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
cargo run -q --bin desktop-ai-avatar-cli -- --config my\config.toml --doctor
```

`[NG]` と `[注意]` の `→` に直し方が出ます。`[--]` は使わない・無くてもよいもので、直さなくてかまいません。
立ち絵・人格・声は、`mode` で話すキャラの分だけを調べます（1 人だけなら、ほかのキャラの立ち絵は要りません）。
次の手順の `-ApiKey`・`-Stt` で用意するもの（API キー、聞き取り）の NG・注意は、ここでは残っていてよく、そのあとに出なくなります。
AI に話しかけずに調べるなら `--no-ai` を足します。


### 6. 入れる（利用者が実行する）

利用者に、PowerShell を開いて次を実行してもらいます。`-ApiKey`（商用モデルのとき）と `-Stt`（声で話しかけるとき）は、要るものだけ付けます。

```powershell
cd <このリポジトリの場所>
powershell -ExecutionPolicy Bypass -File .\setup.ps1 -ApiKey -Stt -Start
```

ポータブル版なら `-Portable <フォルダ>` を足します（例 `-Portable D:\desktop-ai-avatar`）。

ビルドしてアプリを入れ、`my\` の中身を設定のフォルダに写し、診断してから起動します。
あとから `my\` を直したときも、同じコマンド（`-Portable` も同じに。ビルドが要らなければ `-NoBuild`）でもう一度入れます。アプリは先にタスクトレイから終了します。

### 7. 確かめてもらう

1. 画面の隅に立ち絵が出る。
2. 立ち絵の下の欄に「こんにちは」と入れて、返事が声と吹き出しで返る。
   歩き回っている間は欄が出ないので、タスクトレイのアイコンの「話しかける」で出す。
3. （聞き取りを入れたとき）`Ctrl+Alt+Space`（`[stt] hotkey`）を押して話しかける。

終わったら、入れた場所、設定の場所（設定のフォルダの `config.toml`）、オンにした機能、覚えたことの見方・消し方（`/memory`）を短くまとめて伝えます。

## うまくいかないとき

最初に `desktop-ai-avatar-cli --doctor`（入れたあとなら、アプリを入れたフォルダにあります）を見ます。

| 起きていること | 見るところ |
|---|---|
| AI の返事が NG | `→` の直し方と、[docs/connect-ai.md](docs/connect-ai.md) |
| 返事が途中で切れる・空になる | `[openai] max_tokens` を増やす。考えるモデルは、考える分もここに入る |
| 返事が遅い | 小さいモデルにする、人格を短くする、`mode` を 1 人にする |
| 設定を変えても効かない | アプリを再起動したか。タスクトレイで選んだ項目は、設定のフォルダの `state.json` が優先 |
| つなぎ先・キー・通知などを画面で変えたい | タスクトレイのアイコンを右クリックして「設定…」 |
| 自分から話さない・通知を読まない | 記録のフォルダの `events.log` に、話した・話さなかった理由が出る |

## 開発

```powershell
cargo fmt --check
cargo clippy --all-targets
cargo test
```

- 画面は Win32 を直接使う。WebView2・Electron は使わない。依存クレートは増やさない方向で、GPL 系は入れない。
- 主な場所: `src/gui`（常駐版の画面。設定の画面は `setup.rs`、設定ファイルの書き換えは `src/settings.rs`）、`src/avatar`（立ち絵・歩き）、`src/backend/openai.rs`（AI への頼み方）、`src/backend/local`（記憶・辞書・話題）、
  `src/pack.rs`（パックと人格）、`src/doctor.rs`（診断）、`src/paths.rs`（設定と記録の置き場所。ポータブル版の判定もここだけ）。
- ポータブル版は、自分のフォルダの外（レジストリ・ほかのフォルダ）に書かない。
- 依存クレートを変えたら `installer\licenses.ps1` を実行し、`THIRD-PARTY.md` の表も合わせる。
- PR では CI（`.github/workflows/ci.yml`）が、上の 3 つ（警告は失敗扱い）・ライセンスの一覧・依存クレートの弱点・素材や鍵の混入を確かめる。
- 設定の画面は、変えた項目の行だけを書き換える。利用者のコメントとほかの項目を消さない。保存してあるキーは画面に出さない。
- 設定の項目を足したら `config.example.toml` に、送る・残すものを変えたら `PRIVACY.md` に書く。
- API キー・通知や会話の本文・友達の名前を、ログや表示に出さない。
- 方針と予定は [docs/roadmap.md](docs/roadmap.md)。
