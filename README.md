# desktop-ai-avatar

Windows のデスクトップに VOICEVOX のキャラクターを常駐させ、あなたの AI（OpenAI 互換 API）と文字と声で話すアプリです。

> **状態: 試作（0.1.0）。** 作者の個人用クライアントから、素材と個人の設定を取り除いて移したものです。
> デモ用のキャラクターは、冥鳴ひまり・春日部つむぎの 2 人です（ほかは [docs/roadmap.md](docs/roadmap.md)）。

## できること

- 画面の隅に立ち絵を出し、話している間は口パク・まばたき・表情の切り替え（立ち絵の PSD を起動時に直接読みます）
- 立ち絵の下の入力欄、または押して話す（ホットキー `Ctrl+Alt+Space`）で話しかける。聞き取りは手元の whisper.cpp
- 返事を VOICEVOX の声で読み上げる。2 人以上の掛け合いにもできる
- 画面の中を歩き回る（既定はオフ）。立ち絵の PSD だけで動き、腕・脚の部品を用意すると手足を振って歩きます（[packs/README.md](packs/README.md)）
- 時報・おかえり・ゲームの遊びすぎ などを自分から話す（中身はつなぎ先の AI が書きます）
- 会話からあなたのことを覚え、キャラの個性が少しずつ育つ（`/memory` で見る・消す）。起動のあいさつ、季節や天気・お題からの雑談、
  英字の名前の読み方の辞書（`/yomi`）、仲間うちの言葉の意味（`/imi`）も、手元だけで動きます
- 任意（既定はオフ）: 友達のメモ（`/friends on`）、Windows の通知の読み上げ、Steam のフレンドが遊び始めたときの知らせ、それらへの AI のひとこと

常駐中のメモリを小さく保つため、WebView2 や Electron は使わず、Win32 で直接描きます（Rust）。

## 対応範囲

- **Windows 11 のみ**（Win32 を直接使っているため、ほかの OS への移植は予定していません）
- つなぎ先: OpenAI 互換の Chat Completions API（llama.cpp の llama-server、Ollama、LM Studio、クラウドの API など）。
  自分の PC や LAN の中のサーバーを主に想定しています。クラウドにつなぐと、会話の中身がその事業者に送られます（[PRIVACY.md](PRIVACY.md)）
- 声: [VOICEVOX](https://voicevox.hiroshiba.jp/)（利用者が別に入れたものを使います）

## 使い方

### AI に任せる

Claude Code など、パソコンの中のファイルを読んでコマンドを実行できる AI に、このリポジトリを開かせて、次の文を貼り付けます。

```text
このリポジトリの AGENTS.md を読んで、desktop-ai-avatar をこのパソコンにセットアップしてください。
私の環境を調べて、分からないことは最初にまとめて質問してください。
```

AI が、使う AI・話したいキャラクター・呼ばれ方・話し方の好みを聞き、自分用の設定と人格を `my\` フォルダに作ります。
素材の取得・規約の確認・API キーの入力と、最後の `setup.ps1` の実行はあなたが行います。
あとから「話し方をこう変えて」「通知も読んでほしい」と頼むときも、同じように AGENTS.md を読ませてください。

### 自分で進める

1. **AI を用意する**: 例えば [llama.cpp](https://github.com/ggml-org/llama.cpp) の `llama-server`（`http://127.0.0.1:8080/v1`）や
   [Ollama](https://ollama.com/)（`http://127.0.0.1:11434/v1`、モデル名が必要）。日本語が話せるモデルを選んでください。
   Claude・Google AI のサブスクリプションに付く API クレジットを使うこともできます。手順は [docs/connect-ai.md](docs/connect-ai.md)。
2. **VOICEVOX を入れて起動しておく**（[公式サイト](https://voicevox.hiroshiba.jp/)）。アプリは `http://127.0.0.1:50021` を呼ぶだけです。
3. **立ち絵を取得する**: [docs/characters.md](docs/characters.md) の配布元から、規約を読んで取得し、
   立ち絵のフォルダ（既定 `書類\desktop-ai-avatar\素材`）の決まった場所（同じ文書に記載）に置きます。
4. **インストーラーを実行する**（`desktop-ai-avatar-setup-<版>.exe`）。管理者権限は要りません。途中で AI の URL とモデル名を聞かれます。
   聞き取り（whisper.cpp とモデル）は入れるときに公式の配布元からダウンロードし、SHA-256 を確かめます。
   - **コード署名はまだしていません。** 配布ページの SHA-256 と、手元の `Get-FileHash` の結果が同じか確かめてから実行してください。
     スマートアプリコントロールが有効な PC では起動できません。

ソースから入れるなら、4 の代わりに `powershell -ExecutionPolicy Bypass -File .\setup.ps1` を実行します
（Rust と Visual Studio Build Tools 2022 の C++ が要ります。オプションはファイルの先頭に書いてあります）。

設定は `%APPDATA%\desktop-ai-avatar\config.toml`（項目の説明は [config.example.toml](config.example.toml)）。

### 診断

```powershell
& "$env:LOCALAPPDATA\Programs\desktop-ai-avatar\desktop-ai-avatar-cli.exe" --doctor
```

設定・立ち絵・人格・AI・声・聞き取りを順に調べ、直すところと直し方を表示します。AI には短いあいさつを 1 回送ります（送らないなら `--no-ai`）。

### API キー（クラウドの API を使うときだけ）

キーは設定ファイルにもチャットにも貼らず、キーだけを 1 行書いたファイルを作って、その場所を設定に書きます。

```toml
[openai]
base_url = "https://api.example.com/v1"
model = "モデル名"
api_key_file = 'C:\Users\<ユーザー名>\AppData\Roaming\desktop-ai-avatar\openai_api_key.txt'
```

このリポジトリを置いているなら、`setup.ps1 -NoBuild -ApiKey` で、画面に出さずに入力してこのファイルを作れます。環境変数 `DESKTOP_AI_AVATAR_API_KEY` でもかまいません。キーは `https://` でない限り、PC の外へは送りません。

### キャラクター

キャラクターは「パック」（`packs\<id>\pack.toml`）で決まります。名前・色・立ち絵の表情の対応表・声・クレジットを書いたファイルで、
書き方は [packs/README.md](packs/README.md)。自分で作ったパックは `%APPDATA%\desktop-ai-avatar\packs\` に置きます。

### 立ち絵の大きさ

立ち絵かタスクトレイのアイコンを右クリックして、「立ち絵の大きさ」から選びます（50〜150%）。すぐに変わり、次の起動からもその大きさです。
2 人以上なら「〜だけ」で 1 人ずつ変えられます。細かく決めるときは設定ファイルに書きます。

```toml
[avatar]
height = 400      # 100% のときの高さ（ピクセル）

[avatar.sizes]    # キャラの id = %
himari = 90
```

### 人格と掛け合い

人格を書かなくても、どのキャラクターにも合う汎用の話し方・掛け合いで動きます。自分好みにするときは、設定ファイルの隣の `persona\` に書きます。

- `persona\<キャラの id>.md`: そのキャラの一人称・口調・性格・役回り
- `persona\common.md`: 全員に共通の設定（あなたの呼び方、キャラどうしの関係など）

ひな形は [packs/persona-template/](packs/persona-template/)、書き方は [packs/README.md](packs/README.md)。
AI に渡る文は `desktop-ai-avatar-cli --show-prompt` で確かめられます。

声のクレジット（「VOICEVOX:冥鳴ひまり」など）は、アバターとタスクトレイのメニューに表示されます。

## キャラクターについて

パックがあるのは**冥鳴ひまり・春日部つむぎ**、今後の予定は**ずんだもん・四国めたん**です。

- このリポジトリとアプリには、**立ち絵も声も入っていません**。各キャラクターの配布元から、規約に同意して利用者が自分で取得します。
  手順・配布元・規約・クレジットの書き方は [docs/characters.md](docs/characters.md) にまとめています。
- キャラクターの口調をまねた文章（人格・台本）も入れていません。キャラクターの二次創作の条件（非営利など）と、
  このリポジトリのライセンス（商用も可）が合わないためです。
- このアプリは**非公式**です。VOICEVOX・各キャラクターの権利者とは関係ありません。キャラクターを使うときは、
  それぞれの規約（とくに禁止事項）に従ってください。

## ビルド（開発用）

Rust（rustup）と Visual Studio Build Tools 2022（C++）が要ります。

```powershell
cargo test
cargo build --release          # target\release\desktop-ai-avatar.exe（常駐版）と desktop-ai-avatar-cli.exe（コンソール版）
.\installer\build.ps1          # インストーラー（Inno Setup 6 が要る）
```

## ライセンス

コードと文書は、次のどちらかを選べるデュアルライセンスです。

- MIT License（[LICENSE-MIT](LICENSE-MIT)）
- Apache License, Version 2.0（[LICENSE-APACHE](LICENSE-APACHE)）

キャラクターの立ち絵・声・名前はこのライセンスの対象ではありません（権利はそれぞれの権利者にあります）。
組み込んでいる第三者のソフトウェアは [THIRD-PARTY.md](THIRD-PARTY.md)。

## 文書

- [AGENTS.md](AGENTS.md) — AI にセットアップや手直しを頼むときに読ませる手順書
- [docs/connect-ai.md](docs/connect-ai.md) — AI とのつなぎ方（商用モデル・ローカル AI・AI サーバー）
- [docs/roadmap.md](docs/roadmap.md) — 決まっている方針と作る順番
- [docs/characters.md](docs/characters.md) — キャラクターごとの配布元・規約・クレジット
- [packs/README.md](packs/README.md) — キャラクターパックの書き方
- [PRIVACY.md](PRIVACY.md) — 何を読み、どこへ送るか
- [SECURITY.md](SECURITY.md) — 脆弱性の報告
