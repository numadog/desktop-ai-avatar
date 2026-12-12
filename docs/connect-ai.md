# AI とのつなぎ方

このアプリは、OpenAI 互換の API（Chat Completions）に対応した AI とつながります。つなぎ先は、設定の画面（タスクトレイのアイコンを右クリックして「設定…」）の「AI」で選ぶか、`config.toml` の `[openai]` に書きます。
`config.toml` のあるフォルダ（設定のフォルダ）は、インストーラー版が `%APPDATA%\desktop-ai-avatar`、ポータブル版がアプリのフォルダの `data` です。
料金・特典・規約は **2026-12-12 に各公式ページで確かめた内容**です。変わることがあるので、申し込む前に必ず原文を読んでください。

| つなぎ先 | 向いている人 | 会話の送り先 |
|---|---|---|
| [1. 商用モデル](#1-商用モデルサブスクリプションの特典を-api-キーで使う) | 手軽に賢いモデルを使いたい | その事業者 |
| [2. 同じ PC のローカル AI](#2-同じ-pc-のローカル-ai上級者向け) | 性能のよい GPU がある | どこにも出ない |
| [3. AI サーバー](#3-ai-サーバー) | 別の PC で AI を動かしている | そのサーバー |

## 1. 商用モデル（サブスクリプションの特典を API キーで使う）

一部のサブスクリプションには、**API で使えるクレジットが毎月付いています**。これを受け取って正規の API キーを作れば、
契約中のプランの特典の分だけ、このアプリで使えます。クレジットは自動では付かず、受け取りの手続きが要ります。

| サブスクリプション | 毎月の API クレジット | 使い切ったとき |
|---|---|---|
| Claude Max | $100 | 追加の残高が無ければ、次の月まで API が止まる（プランの料金には上乗せされない） |
| Claude Ultra | $200 | 同上 |
| Claude Team | Standard 1 席 $20、Premium 1 席 $100（組織で共有。上限などは公式ページ） | 同上 |
| Claude Pro | なし（API は別料金） | — |
| Google AI Pro | $10 | 公式ページに明記が見つからない。**先に支出の上限を設定する** |
| Google AI Ultra（5x） | $40 | 同上 |
| Google AI Ultra（20x） | $100 | 同上 |
| ChatGPT の各プラン | このアプリは未対応（下の「ChatGPT」） | — |

### Claude（Max・Ultra・Team）

公式の説明: [毎月の API クレジット](https://support.claude.com/en/articles/17154008)、[OpenAI 互換の API](https://platform.claude.com/docs/en/api/openai-sdk)

1. ブラウザで claude.ai を開き、Settings > Billing（Team は Organization settings > Billing。所有者だけ）へ進む。加入から 7 日たっている必要がある。
2. 「API credits」の「Link organization」で、クレジットを受け取る Claude Console の組織を選ぶ（または新しく作る）。
   **結び付けられる組織は 1 つだけで、自分では変えられません。**
3. [Console の API キーのページ](https://platform.claude.com/keys/api-keys)で、その組織のキーを作る。
4. [キーを保存](#api-キーの保存)して、次のように設定する。

```toml
[openai]
base_url = "https://api.anthropic.com/v1"
model = "claude-haiku-5-5"
api_key_file = 'openai_api_key.txt'
json_mode = false        # Claude はこのアプリの JSON 指定に対応していない（true だと 400 エラー）
# temperature は書かない   # 新しいモデルは 1 より小さい値を受け付けない
```

- 使い切れなかったクレジットは、請求期間の終わりに消えます。
- Anthropic は、この OpenAI 互換の API を主に試用・比較のためのものとしています。動きが変わることがあります。

### Google AI（Pro・Ultra）

公式の説明: [Google AI プランと API](https://ai.google.dev/gemini-api/docs/google-ai-plans)、[OpenAI 互換の API](https://ai.google.dev/gemini-api/docs/openai)

1. 契約している本人の Google アカウントで Google AI Studio を開き、左のメニューの「Claim monthly credits」を選ぶ（ファミリーの共有メンバーは対象外）。
2. 案内に沿ってプロジェクトを選び、「Set up billing」で請求先を設定する。
   **新しく前払いの請求先を作るときは、支払い方法と最低 $5 の前払いが要ります。** 前払いの残高が 0 になると、クレジットも止まります。
3. 「Redeem and Continue」で受け取り、「Select key」で有料枠のキーを結び付ける。
4. プロジェクトの毎月の支出の上限（spend cap）を設定する。
5. [キーを保存](#api-キーの保存)して、次のように設定する。

```toml
[openai]
base_url = "https://generativelanguage.googleapis.com/v1beta/openai"
model = "<AI Studio に出ているモデル名>"
api_key_file = 'openai_api_key.txt'
```

- サブスクリプションが無くても無料枠のキーを作れますが、**無料枠の内容は Google の製品の改善に使われます**（[料金のページ](https://ai.google.dev/gemini-api/docs/pricing)）。
  会話や通知の中身を送るアプリなので、有料枠をすすめます。

### ChatGPT

OpenAI には、手元で動くオープンソースのアプリが、本人の同意を得て ChatGPT のプランの枠を使う公式の仕組みがあります
（[Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source)）。API キーは使わず、アプリ側の対応が必要です。**このアプリはまだ対応していません**（予定）。
それまでは、OpenAI の API キー（プランとは別の従量課金）を使ってください。

## 2. 同じ PC のローカル AI（上級者向け）

[llama.cpp](https://github.com/ggml-org/llama.cpp) の `llama-server` か [Ollama](https://ollama.com/) を入れて起動しておきます。API キーは要りません。

```toml
[openai]
base_url = "http://127.0.0.1:8080/v1"     # llama-server。Ollama は http://127.0.0.1:11434/v1
model = ""                                # Ollama はモデル名が必須
```

日本語が話せるモデルを選んでください。ゲームと同時に使うと、GPU のメモリを取り合います。

## 3. AI サーバー

LAN の中の別の PC などで、上と同じサーバーを動かしてつなぎます。

```toml
[openai]
base_url = "https://ai.example.lan/v1"
```

- API キーを使うなら `https://` が必要です。このアプリは、暗号化なしの `http://` では PC の外へキーを送りません。
- サーバーをインターネットへ直接公開しないでください。

## API キーの保存

設定の画面の「AI」の「API キー」に入れて保存します。Claude と Gemini のキーは形で見分けて、つなぎ先・URL・モデルを自動で合わせます（モデルはあとから変えられます）。
設定のフォルダの `openai_api_key.txt` に書かれ、画面にはもう出ません。
キーは設定ファイルにもチャットにも貼らないでください。AI にセットアップを手伝ってもらうときも、この手順だけは自分で行います。

画面を使わずに保存するときは、次のようにします。

1. 設定のフォルダに `openai_api_key.txt` をメモ帳で作り、キーだけを 1 行書いて保存する。
   ソースから入れた人は `powershell -ExecutionPolicy Bypass -File .\setup.ps1 -NoBuild -ApiKey`（ポータブル版は `-Portable <フォルダ>` も付ける）でも作れる（入力は画面に出ない）。
2. `api_key_file = 'openai_api_key.txt'` と書く（相対パスは設定のフォルダから見る）。環境変数 `DESKTOP_AI_AVATAR_API_KEY` でもよい。

ほかの人に見られたかもしれないときは、発行元のページでそのキーを無効にして作り直してください。

## うまくつながらないとき

| 表示 | 見るところ |
|---|---|
| 400 | 「返事の形を JSON に指定する」を外し（`json_mode = false`）、`temperature` の行を消す |
| 401・403 | キーの書き間違い、キーを作った組織・プロジェクト |
| 404 | `base_url` と `model` の名前 |
| 429 | クレジットの残り、支出の上限、回数の制限 |
