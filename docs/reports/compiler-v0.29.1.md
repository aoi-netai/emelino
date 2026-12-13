# Emela v0.29.1 への移行

2026-12-14 に [公式リリース v0.29.1](https://github.com/emela-lang/emela/releases/tag/v0.29.1)
のコミット `2ab6892a176ba81993d152083c062cc4febcfa05` へ更新した。
Cargo.toml と Cargo.lock で変更した依存は `emela-syntax`、`emela-resolve`、
`emela-types`、`emela-core`、`emela-lir` の5つ。実装とテストのコミットは
`680c366334ceb2e864f7e5c6416d139e67617749`。[検証結果とハッシュ](compiler-v0.29.1.json)を別に記録した。

## 利用中のプロジェクトへの影響

Emela の CLI では v0.29 から C ビルドターゲットが削除された。
emelino は公開 API から `Roots::Public` で Flow を構築し、外部宣言の言語に
`c` を指定して組み込み用の C を生成する。`@external(c, "...")` は引き続き使用できる。
ホストの副作用を伴う外部関数は `uses {}` を外し、同じモジュールのハンドラーから呼ぶ。
[ボードのハンドラー](../../crates/emelino-cli/lib/embedded/board.emel) と
[LSM9DS1 の待ち時間](../../examples/lsm9ds1/delay.emel) でこの形を使っている。

| v0.27 で使用していたもの | v0.29.1 での扱い |
| --- | --- |
| `Fiber.scope` と `Fiber.fork` | `with tasks = Task.Group { ... }` と `tasks.start`。本体が終わると未完了の子を取り消して解放を待つ |
| `Fiber.join(child)` | `Task.join(child)` または `child.join()` |
| グループ本体の終了後も子の処理を待つ場合 | `Task.Background(on_failure: ...)` で失敗の通知先を指定する |
| `Fiber.deferred()` | `with done = Deferred[Int] { ... }` で生成し、`done.complete(42)`、`done.await()` と呼ぶ |
| `Fiber.await` と `Fiber.interrupt` | 同じ意味の置き換えはない。結果とエラーの伝え方、グループの寿命を再設計する |
| `gpio = use Gpio.Gpio` | `gpio <- Gpio.Gpio` で効果を束縛する。ハンドラーの初期化では `Self(...)` を使う |
| 以前の `program.backend.json` と最小 Flow | producer が異なるため受理しない。ソースから再生成し、C の呼び出し元も新しいヘッダーで再ビルドする |

外側の保存 schema は1を維持した。JSON の revision だけを書き換える移行は提供しない。
純粋な関数でも特殊化後のコールバック型に証拠引数が残る場合がある。
引数と所有権は生成した C ヘッダーを参照する。

```sh
cargo build --locked -p emelino-cli
target/debug/emelino build examples/answer.emel --config examples/answer.json --out-dir out/answer
target/debug/emelino build --input out/answer/program.backend.json \
  --config out/answer/program.config.json --out-dir out/replay
```

プロジェクトでは `emelino build --emit c` で C と保存入力を生成できる。
[言語サーバー](../lsp.md)では標準ライブラリへの定義ジャンプ、
ローカル関数と `loop` の補完、予約語候補と非推奨構文の警告に対応した。
`source_v029` は `loop`、ローカル関数、`where` 付き match・escape、
`Std.Json` と `Encode`・`Decode` の導出を検証する。

## IR 対応表と回帰試験

[現行 IR 対応表](ir-v0.29.1.md) で上流の462定義を照合した。
v0.27.0 の437件から29件追加、4件廃止となった。新しい Heap 専用情報7件は
Flow への混入を拒否する。文字列と配列の演算、複数キー分岐、型情報、並行処理は
[項目別の実装・試験一覧](ir-v0.29.1.json)で追跡する。
従来の [固定台帳](../compiler-coverage.md) は428定義・226文脈・115試験 ID を保持している。

固定旧ソース169本のうち、121本は構文や API の移行を含め現行フロントエンドから C を生成した。
1本は未処理の効果を診断した後、具体的なハンドラー付きの入口を使って生成した。
旧周辺機器 API の1本は期待する診断を確認した。
残る46本は旧 API などの拒否を検証し、[テスト専用の固定 IR](../../crates/emelino-cli/tests/compat/v029/README.md)
を使って C 生成と従来の観測を確認した。元の170ファイルのハッシュは維持した。

## 検証結果

- ワークスペース試験は **491 件成功、失敗0件、無視0件**。書式検査、Clippy、IR の機械照合も成功した。
- [組み込み検証](embedded-v0.29.1.md)では、サンプル10構成を既定と最適化有効の両方で再生成し、
  5ボード22構成のファームウェアをビルドした。エミュレーターでは14件成功、
  Pico 系8件は素の SDK でも再現するモデル制約。実機での動作は未確認。
- 新規の `Task.Group`、`Queue`、`Semaphore` を組み合わせたプログラムは、
  NUCLEO-F446RE と Arduino Nano 33 BLE の Renode モデルで正常系と異常系を確認した。
- [性能とメモリの比較](runtime-v0.29.1.md)で、既定設定の6ケースは移行前後で確保回数と
  最大生存量が一致した。`ArrayMapRange` が使える例では `--core-opt` により
  最大生存量が 49,280 バイトから 1,152 バイトに減った。

```sh
cargo test --workspace --locked --offline --no-fail-fast
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
python3 tools/check_ir_coverage.py
cargo test --locked --offline -p emelino-cli --test reused_pipeline retains_every
```

## 残る制約

- Core 最適化は `build`・`flow` のソース入力で `--core-opt` を指定したときに有効になる。
  一部の State 操作で上流の型検証に失敗するため既定は無効。保存済み入力の再生には指定できない。
- Queue または Deferred が自身を捕捉したクロージャを保持する例では、
  上流の型検査でスタックを使い切る場合がある。自己参照の回避と従来の const の差分は
  [本体依存の既知差分](../upstream-known-issues.md) に記載した。
- 単独の同期 C 入口から即時に完了できない操作を呼ぶと、解放後にボードの停止フックへ通知する。
  別関数が実際に待機する場合には中断可能な呼び出し元を使う。
  [固定容量と中断の契約](../architecture.md#async-runtime)を参照する。
