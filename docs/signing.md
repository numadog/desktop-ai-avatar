# コード署名の調べ（2026-12-06、各社・Microsoft の一次情報）

署名していないと、スマートアプリコントロール（SAC）が有効な PC では起動できず、SmartScreen も警告を出す。
規約・価格は変わるので、決める前に原文をもう一度読むこと。

## Windows 側の判定

- **SAC**: クラウドの判定で安全と予測できなければ、Trusted Root Program の CA が出した有効な署名があれば許可する。
  通常の（EV でない）署名で足り、評判の蓄積は要らない。インストーラーだけでなく、**実行するすべての exe が対象**
  （[概要](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview)、
  [署名](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control)、
  [サポート](https://support.microsoft.com/en-us/topic/what-is-smart-app-control-285ea03d-fa88-4d56-882e-6698afdb7003)）
- **SmartScreen**: 別の仕組み。OV でも EV でも、評判が溜まるまで警告が出る（EV の優遇は 2024 年に廃止）
  （[SmartScreen reputation](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)）

## 選択肢

| | SignPath Foundation | Certum Open Source | Azure Artifact Signing |
|---|---|---|---|
| 費用 | 無料 | €49（クラウド）/ €69（カード）/年 ※表示の食い違いあり | $9.99/月〜 |
| 日本の個人 | 可（財団の裁量で審査） | 可と思われるが、日本の公共料金請求書・自動本人確認の扱いは明記なし | **不可**（個人は米国・カナダのみ） |
| 発行者名 | 「SignPath Foundation」 | 本人名＋「Open Source Developer」 | 本人名 |
| 鍵 | SignPath の HSM（手元に来ない） | SimplySign（スマホアプリ）か物理カード | Azure |
| ビルド | **GitHub Actions の GitHub-hosted runner 必須**（出所の検証） | 手元でも可（CI から無人で使えるかは未確認） | 公式の GitHub Action あり |
| 出典 | [terms](https://signpath.org/terms)、[origin verification](https://docs.signpath.io/origin-verification)、[GitHub](https://docs.signpath.io/trusted-build-systems/github) | [商品](https://shop.certum.eu/code-signing.html)、[必要書類](https://support.certum.eu/en/code-signing-required-documents/) | [quickstart](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart)、[価格](https://azure.microsoft.com/en-us/products/artifact-signing) |

SignPath Foundation の義務（terms）: リポジトリと SignPath の全員が MFA、役割（作者・確認者・承認者）を決めて
**リリースごとに署名を手で承認**、ホームページに「Code signing policy」節（謝辞・役割・プライバシー）、
外へデータを送るソフトはインストール時にプライバシーポリシーを見せて送信を止める手段を用意、アンインストールの手段。
ほかに無料で証明書を出す財団は見つからなかった（Microsoft Learn の
[署名の選択肢](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options)も OSS 向けは SignPath Foundation だけ）。

Microsoft Store（個人の登録は無料）に MSIX で出せば Microsoft が署名するが、Inno Setup の exe のままでは解決しない。

## 方針（2026-12-12 に決定: 無料のもの）

1. **SignPath Foundation** に申し込む。そのためにビルドを GitHub Actions へ移し、Code signing policy を README に載せる。
   インストール時にプライバシーの説明を見せる（インストーラーで PRIVACY.md を表示する形にした）。申請は公開後（「リリース済み」が条件）
2. それまでは未署名＋SHA-256。SAC が有効な PC では動かないことを README に書いておく（済み）
