# キャラクターパック

デスクトップに出るキャラは、1 人 1 フォルダの「パック」で決まります。コードには特定のキャラを書きません。

```
packs\
  cast.toml           顔ぶれ（並べる順・掛け合いの呼び名）
  persona-template\   人格のひな形（キャラ 1 人分と、全員に共通の設定）
  <id>\
    pack.toml         名前・色・立ち絵・表情表・声（必須）
    lines.toml        自分から話すときの決まり文句（任意。無ければ AI に書いてもらう）
    persona.md        人格（任意。OpenAI 互換の接続で使う。gateway ではサーバー側の人格を使う）
```

`<id>` は英小文字・数字・`-`・`_` だけ（`duo` は使えない）。会話のモード名・台本の話者名にもなります。

## 探す場所

上から順に見て、すべてのパックを集めます。同じ id のパックがいくつもあれば上のものを使います。`cast.toml` も最初に見つかったものを使います。

1. 設定ファイルの `packs_dir`
2. exe の隣の `packs\`（インストーラーが入れる場所）
3. 設定のフォルダの `packs\`（`%APPDATA%\desktop-ai-avatar\packs\`。ポータブル版は `data\packs\`）
4. （開発時のビルドだけ）リポジトリの `packs\`

パックが 1 つも無いときは、立ち絵・声なしで会話だけできます。

## cast.toml

```toml
characters = ["himari", "tsumugi"]  # 並べる順（左から）。書かなければフォルダのパックを order 順に全員
label = "ふたりの掛け合い"          # 全員で話すモードの呼び名（メニュー・タイトル）
```

## pack.toml

```toml
name = "ひまり"                  # 吹き出しに出す短い呼び名（必須）
full_name = "冥鳴ひまり"          # 会話の履歴・AI に渡す名前（省略時 name）
color = "#6B4A8C"                # 名前の色
order = 1                        # cast.toml が無いときの並び順
stt_hint = "ひまり"               # 聞き取り（whisper）に先に教える呼び名
credit = ["VOICEVOX:冥鳴ひまり"]  # アプリに出すクレジット（声・立ち絵の利用規約で必要なもの）
psd = '%ASSETS%\立ち絵\a.psd'      # 立ち絵の PSD。パックからの相対パス・%ASSETS%（素材フォルダ）・%USERPROFILE%・%PUBLIC%・%OneDrive% が使える
scale = 1.0                      # 立ち絵の大きさの倍率（素材ごとのキャンバスの違いを合わせる。使う人の好みの大きさは設定の [avatar.sizes]）
aizuchi = '%ASSETS%\相づち'       # 相づちの声のフォルダ（下の「相づち」）
# lines = 'lines.toml'           # 省略時はパックの lines.toml があれば使う
# persona = 'persona.md'         # 省略時はパックの persona.md があれば使う
# lines と persona は、パックのフォルダの中のファイルだけを書ける
```

`%ASSETS%` は設定の `assets_dir`（素材フォルダ。インストーラーで選んだ場所）、省略時は `書類\desktop-ai-avatar\素材`。

知らない項目があるとそのパックは読み込まれず、起動時に警告が出ます（書き間違いに気づけるように。`[rig]` の中は、知らない項目を無視します）。

**素材（立ち絵・声）の多くは再配布が禁止されています。** パックには置き場所だけを書き、素材そのものは
git にもインストーラーにも入れないでください。

### 声 `[voice]`

VOICEPEAK（製品版の CLI）:

```toml
[voice]
engine = "voicepeak"
narrator = "<ナレーター名>"                            # voicepeak.exe --list-narrator
emotions = ["happy", "fun", "angry", "sad"]           # voicepeak.exe --list-emotion "<名前>"
```

VOICEVOX（各自で入れておく。エンジンはアプリが起動する。設定の `voice.voicevox_url`、既定 127.0.0.1:50021。PC の外は指せません）:

```toml
[voice]
engine = "voicevox"
speaker = 3                                  # スタイルの ID（http://127.0.0.1:50021/speakers）
styles = { happy = 1, angry = 7, sad = 76 }  # 感情 → スタイル ID（無い感情は speaker のまま）
speed = 1.1                                  # 話す速さ（0.5〜2.0）
```

VOICEVOX の声を使うときは、キャラごとの利用規約に従って `credit` に「VOICEVOX:キャラ名」を書いてください。

`[voice]` が無いキャラは読み上げません（吹き出しだけ）。

### 表情表 `[face]` と `[faces.<表情>]`

PSD のレイヤーを「グループ/レイヤー」の名前で指定します（入れ子は `/` でつなぐ）。どれも候補の並びで、
PSD にある最初のものを使います（素材集の版によって名前が違うときのため）。

```toml
[face]
body = ["体"]               # いつも描くレイヤー（必須。体・髪など。下から順に重ねる）
blink = ["目/閉じ目"]        # まばたきの閉じ目

[faces.idle]                # 普段の顔（必須）。ほかの表情で書かなかった項目はここから引き継ぐ
brow = ["眉/普通眉"]
eyes = ["目/普通目"]
cheek = ["ほっぺ/ほっぺ"]
mouth = [["口/ほほえみ"], ["口/あは"], ["口/あはー"]]   # 閉じ・半開き・開き（話している間に切り替える）

[faces.listening]           # 聞き取り中
eyes = ["目/カメラ目線", "目/普通目"]

[faces.thinking]            # 考え中
brow = ["眉/困り眉"]

[faces.happy]               # 感情。名前は [voice] の emotions / styles と合わせる
eyes = ["目/にっこり"]
can_blink = false           # 閉じ目と重ねるとおかしい目（笑い目など）
extra = ["涙"]              # 足して描くレイヤー
```

素材によっては、次の書き方も使えます。

- **グループ名だけ**を書くと、そのグループのレイヤーをまとめて 1 枚として描きます（頬が 2 枚に分かれているときなど。例 `cheek = ["チーク通常"]`）。
- **顔の土台 `skin`**: 目の形に合わせて顔の線も変わる素材（「顔差分」と「目差分」が組になっているもの）向け。
  表情ごとに `skin = ["顔差分/顔ジト目"]`、まばたきのときは `[face]` の `blink_skin = ["顔差分/顔目閉じ"]`。
`idle`・`listening`・`thinking` と、声の感情名がそろっていれば十分です。AI が返した感情に表情が無ければ
`idle` で描きます。PSD のレイヤー名は `cargo test real_assets_have_every_face_part -- --nocapture`
（開発時）や、画像編集ソフトのレイヤー一覧で確かめられます。

### 歩き用の立ち絵 `[walk]`（任意）

歩き回るモードで、いつもの立ち絵の代わりに使う小さな立ち絵（デフォルメなど）。書き方は `[face]`・`[faces.*]` と同じで、
頭に `walk.` を付けます。無ければいつもの立ち絵を縮めて使います（設定の `[avatar.walk] figure = "stand"` でも同じ）。

```toml
[walk]
psd = '%ASSETS%\デフォルメ\デフォルメ.psd'
height = 260          # 描く高さ（px、100% のとき）
facing = "left"       # 絵が向いている側: left / right / front（進む向きと違うときだけ反転する）
# frames = 'walk-frames'   # コマ素材のフォルダ（省くとパックの walk-frames/ があれば使う）

[walk.face]
body = ["縁取り/縁取り", "本体"]
blink = ["目-23/まばたき"]

[walk.faces.idle]
eyes = ["デフォルト/正面"]
mouth = [["口-21/デフォルト"], ["口-21/ほう"], ["口-21/開口"]]

[walk.gaze]           # 視線の差分（絵に描いてある向きで。任意）
left = ["デフォルト/左"]
right = ["デフォルト/右"]
up = ["デフォルト/上"]
down = ["デフォルト/下"]
```

PSD のレイヤー名の一覧は `desktop-ai-avatar-rig --layers <PSD>` で出せます。視線は、目が `idle` の目のままの表情のときだけ替えます。
構ってほしくて窓の上に乗ったときの顔は `[walk.faces.eager]`（わくわく）・`peek`（窓をのぞき込む。目を書かなければ視線の「下」）・
`pout`（むくれる）・`dejected`（しょんぼり）に書けます（無ければ fun・listening・sulky・sad）。
表情を並べて確かめるには `desktop-ai-avatar-rig --walk <パック> <PNG> [高さ] eager peek@down pout dejected`。

### 歩き方（部品なし／部品あり）

- **部品なし（既定）**: PSD だけで歩きます。体は切り分けず、全体を左右にゆらします。用意するものはありません。
- **部品あり**: 腕・脚を分けた絵（下の「部品」）を用意すると、腕と脚を振って歩きます。読めないときは部品なしの歩き方になります。

どちらになるかは `desktop-ai-avatar-rig --walk <パック> <PNG>` の表示と、書き出された歩きのコマで確かめられます。

**部品**（任意・個人利用）: いつもの立ち絵は `[rig]` に書きます。`parts` は部品の PNG の名前の頭（`<parts>.胴.png`・`.腕1.png`・`.脚1.png` など。
PSD と同じ大きさのキャンバス）、`[[rig.arm]]` の `pivot` は腕を振る軸（肩。PSD の画素）、`shape` は腕を囲む多角形（部品を作る道具が使う）です。

```toml
[rig]
parts = '%ASSETS%\部品\a'

[[rig.arm]]
pivot = [620, 900]
shape = [[560, 880], [680, 880], [700, 1300], [540, 1300]]
```

歩き用の立ち絵の `[walk.rig]` は `[rig]` と同じ書き方で、`layer`（部品にするレイヤー。縁取りが別のレイヤーなら体の方）と
`legs_crop`（脚の絵を描かせた切り抜き）も書けます。AI に渡す絵は `desktop-ai-avatar-rig --input <PSD> <レイヤー> <出力> x y 一辺`、
部品は `desktop-ai-avatar-rig --walk-rig <パック>` で作ります。縁取りが別のレイヤーの立ち絵は、`[walk.outline]` で縁取りを描かずに
描くたびに引き直すと、振った腕・脚にもふちがつきます:

```toml
[walk.outline]
layer = "縁取り/縁取り"   # 描かないレイヤー
white = 17                # 白い帯の幅（PSD の画素）
black = 26                # その外の線の幅
# color = [12, 12, 12]    # 外の線の色
```

**コマ素材**（任意・個人利用）: `walk-frames/<動作>/` に連番の PNG を置くと、その動作の間は表情・腕・脚の代わりにそのコマを描きます。
`a_*.png` は始めに 1 回、`b_*.png` はくり返し。名前の最後の数字がそのコマを見せる ms です（例 `b_01_120.png`。無ければ 125）。
動作の名前: `stand` `walk` `held` `struggle` `land` `petted` `sleep` `play` `dance` `nod` `jump` `eager` `peek` `pout` `dejected` `joy`。
PSD と同じ大きさのキャンバスに描けばそのまま重なり、違う大きさなら高さを合わせて横は真ん中に置きます。
素材から作った絵なので、配ったり git に入れたりしないでください。

### 相づち `aizuchi`

AI が考えている間に鳴らす短い声（「うんうん」「んー」など）。フォルダに WAV と CSV を置きます。
CSV は 1 行 1 ファイルで「ファイル名, …, 分類, …」（VOICEPEAK おまけの「ぴた声」と同じ形。3 列目が分類）。
使う分類: 送ったとき `うんうん` `ふんふん`、考え中 `んー` `ん？`、返事が来たとき `ほぉ` `へー`（無い分類は鳴らしません）。

## lines.toml（任意）

自分から話すとき（時報・おかえり・ゲーム・通知・雑談）の決まり文句です。**無ければ AI に書いてもらいます**
（gateway・OpenAI 互換のどちらでも）。書いた項目だけ手元で言い、書かなかった項目は AI に任せます（通知は別。表の下）。
AI から返事が来ないときは、時報・おかえり・ゲームだけ「いま、9時。」のような標準の短い言い方で言います。

各項目は `[感情, 文]` の並びで、ランダムに 1 つ選びます。感情は `neutral` か、表情表・声にある名前。

```toml
signal_open = [
  ["neutral", "{h}時だよ。"],
  ["happy", "あ、{h}時。"],
]

[[signal_comment]]          # 時報のあとのひとこと（時の範囲ごと）
from = 12
to = 13
lines = [["happy", "お昼だね。"]]

[[duo]]                     # 全員で話すモードの雑談の掛け合い（出てくる話者が全員そろっているときだけ）
lines = [
  ["himari", "neutral", "ねえ、今日なにかいいことあった？"],
  ["tsumugi", "happy", "こうしてお話しできたことかな。"],
]
```

2 人以上いるときは、別々のキャラが「呼びかけ（`*_open`）」と「ひとこと（`*_comment`）」を言います。
各キャラの lines.toml から、そのキャラが言う文を選びます。

| 項目 | いつ | 差し込み |
|---|---|---|
| `signal_open` / `signal_comment` | 時報 | `{h}` 時 |
| `welcome_open` / `welcome_comment` | 席に戻ったとき | `{away}` いなかった長さ（「20 分」など） |
| `game_start_open` / `game_start_comment` | ゲームを始めたとき | `{name}` ゲームの呼び名 |
| `game_long_open` / `game_long_comment` | 長く遊んでいるとき | `{name}`、`{time}` 遊んだ長さ |
| `chatter_solo` | 1 人のときの雑談 | なし |
| `notice_direct` | 個人からのメッセージ | `{sender}` 送り主（「○○さん」）、`{app}` アプリ名 |
| `notice_direct_many` | 同じ人から何件も | `{sender}`、`{n}` 件数、`{app}` |
| `notice_group` | グループのメッセージ | `{sender}`、`{group}`、`{app}` |
| `notice_channel` | サーバーのチャンネル | `{sender}`、`{channel}`、`{server}`、`{app}` |
| `notice_body` / `notice_body_last` | 本文を読む（最後の 1 件は `_last`） | `{body}` |
| `notice_announce` | お知らせ係の Bot（設定の `notify.announcers`） | `{body}`（本文の無い通知なら「○○からお知らせ。」）、`{sender}` |
| `notice_other` / `notice_other_body` | その他のアプリの通知 | `{app}`、`{title}` / `{body}` |
| `notice_needs_reply` | その他のアプリの通知が返事を待っているとき（いまは Claude のセッションの質問）、最後にひとこと | `{app}`、`{title}` |
| `notice_summary` / `notice_summary_who` | 一度にたくさん届いたとき | `{n}` 件数、`{names}` 送り主の一覧 |
| `notice_playing` / `notice_playing_noname` / `notice_playing_comment` | フレンドがゲームを始めた | `{sender}`、`{game}` |

通知（`notice_*`）は、書かなかった項目も AI には任せず、「○○さんからメッセージ。」のような標準の短い言い方で読みます。

## persona.md（任意）

OpenAI 互換の接続（`backend = "openai"`）で、そのキャラの人格として AI に渡す文章です。口調・一人称・
呼び方・性格などを自由に書きます。gateway（自作サーバー）では使いません（人格はサーバー側にあります）。

置き場所は 2 つあります。

| 場所 | 使いみち |
|---|---|
| 設定ファイルの隣の `persona\<id>.md` | 自分用の人格。パックの `persona.md` より優先。アプリを更新しても消えない |
| パックの `persona.md` | 自分で作ったパックに付ける人格 |

設定ファイルの隣の `persona\common.md` は、全員に共通の設定（ユーザーの呼び方、キャラどうしの関係、避けてほしいことなど）です。

ひな形は [persona-template/](persona-template/) にあります。AI に渡す前に次の所を除くので、ひな形は埋めたい所だけ書けば使えます。

- `<!-- -->` で囲んだ説明
- 値の無い項目（`- 一人称:` だけの行）と、中身の無い見出し

人格が無いキャラには、どのキャラにも使う汎用の話し方を渡します。一人称や口癖を使いすぎない・関係が書かれていなければ対等な友だちとして話す・
同じことを繰り返さない、といった演じ方と掛け合いの決まりは、人格の有無にかかわらずアプリが足します。
全体は `desktop-ai-avatar-cli --show-prompt` で見られます。
