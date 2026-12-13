# Emela v0.29.1 と emelino の IR 対応表

[機械照合用の一覧](ir-v0.29.1.json)は、Emela
[`2ab6892a`](https://github.com/emela-lang/emela/tree/2ab6892a176ba81993d152083c062cc4febcfa05)
で [固定表](../reference/legacy-flow/flow-ir-inventory.json) と同じ範囲を読み直した結果である。
対象は `emela-lir` の `ir.rs`・`repr.rs` の公開定義と、Flow が参照する
`emela-core` の `Builtin` および `scope.include` の15型。
Core の式木、最適化パス、標準ライブラリの API 一覧は対象外とする。

| 比較元 | 比較元の ID | v0.29.1 に残る ID | 追加 | 廃止 | 現在 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [旧台帳](../compiler-coverage.json) | 428 | 424 | 38 | 4 | 462 |
| [v0.27.0](compiler-v0.27.0.json) | 437 | 433 | 29 | 4 | 462 |

462件は enum 21、struct 18、型別名5、variant 221、field 197に分かれる。
field にはタプル引数も含む。例えば `Type::Array` と `Type::Array.0` は1つの型構成子とその引数である。
件数は構造の照合単位であり、実行できる命令数や試験数とは異なる。
この表の状態は `mapped` とする。個別試験の実行結果は[検証記録](../compiler-coverage.md)を参照する。

## 差分と試験入口

追加38件のうち9件は v0.27.0 ですでに存在した `Type::Array` とその型引数、
`Builtin::Array{Concat,FromList,Get,Set,Size,Slice,ToList}` である。
[配列試験](../../crates/emelino-cli/tests/source_arrays.rs)と合わせて追跡する。
残る29件を下表に示す。実装関数と試験名は JSON の `evidence` に記載した。

| v0.27.0 からの追加 | ID 数 | 取り扱いと試験 |
| --- | ---: | --- |
| `Builtin::StringAsciiLower`、`StringAsciiUpper`、`RuntimeOp::Concat` | 3 | ASCII 以外のバイト、NUL、重なる入力と出力、容量超過を[文字列の試験](../../crates/emelino-cli/tests/source_v029_builtins.rs)で扱う。 |
| `Builtin::ArrayGetOr`、`ArrayLoadUnchecked`、`ArrayMapRange` | 3 | [最適化後の Flow](../../crates/emelino-cli/tests/source_v029_builtins.rs)で演算の出現を確認し、評価順と所有権を調べる。 |
| `FiberOp::{Queue,Offer,TryOffer,Take,QueuePoll,Size,Close}` | 7 | [Queue](../../crates/emelino-cli/tests/source_synchronization.rs) の受け渡し、待機、close とキャンセルを扱う。 |
| `FiberOp::{Semaphore,Acquire,TryAcquire,Release,Available}` | 5 | [Semaphore](../../crates/emelino-cli/tests/source_synchronization.rs) の許可数、返却、待機の取り消しを扱う。 |
| `FiberOp::Scope.background` | 1 | [Task](../../crates/emelino-cli/tests/source_tasks.rs) の終了待ち、失敗通知、割り込みを扱う。 |
| `EffectDef.display`、`FnType.uses` | 2 | [保存・再読込](../../crates/emelino-cli/src/upstream_adapter/tests.rs)で `Option<&'static str>` を `Option<String>` に変換し、`uses` と `ev` を別々に保持する。[ABI 正規化](../../crates/emelino-compiler/src/backend/lower/effects.rs)で `uses` の差を畳み、証拠引数の有無には `ev` を使う。 |
| `Case.keys` | 1 | 旧 `Case.key: CaseKey` を `Vec<CaseKey>` に変更した。[同期処理](../../crates/emelino-cli/src/upstream_adapter/tests.rs)と[中断後の復帰](../../crates/emelino-compiler/src/backend/lower/p7_switch_frame_tests.rs)で複数キーが同じ分岐先を共有する。空・重複・型違いは拒否する。 |
| `Function.{borrowed,drop_kinds,reuse,rc_local_bases}`、`DropKind` と `Generic`・`Block` | 7 | Heap IR の所有権情報。`Stage::Flow` と表示されていても非空なら[アダプタで拒否](../../crates/emelino-cli/src/upstream_adapter/tests.rs)する。 |

廃止4件のうち1件は上記 `Case.key`。残り3件の `FiberOp::Await`、`FiberOp::Await.exit`、
`FiberOp::Interrupt` は上流から消えた。emelino の[独自 IR](../../crates/emelino-compiler/src/contract/ir.rs)
では `raw_only` として保持し、[中断する呼び出し元の検査](../../crates/emelino-compiler/src/backend/lower/p7_contract_tests.rs)と
[終了処理の完了待ち](../../crates/emelino-compiler/src/backend/lower/fiber_tests.rs)に使う。
旧ソース API は再導入していない。[保存形式](../../crates/emelino-compiler/src/input.rs)は
`producer_revision` を固定しており、[v0.27.0 の保存データは拒否する](../../crates/emelino-compiler/tests/backend_input.rs)。

### 型の具体化と raw IR の失敗処理

関数を含む列挙型のフィールドでは、効果集合の型引数を具体化すると `uses` が再び推論される。
[型の置換](../../crates/emelino-compiler/src/semantics/types.rs)では、元の型表にこの値を残し、
バックエンドでは入れ子になった関数型ごとに ABI を正規化する。
[保存入力の試験](../../crates/emelino-compiler/tests/backend_input.rs)は
`uses` だけが異なる型を共有し、`ev` が異なる型を拒否するケースを扱う。

通常の `Task.Background` は上流が各タスクを `Exit.attempt` で包むため、
型付きの失敗を `on_failure` に通知し、ほかのタスクの完了を待つ。
raw IR ではこの処理を経由しない `Fork` も記述できる。
子の失敗が先に直接スコープに伝わった場合は既存のグループ同様に残りを中断する。
本体が解放処理中に失敗した場合も最初のエラーを保持し、後続のエラーは注記に変換して解放する。
[回帰試験](../../crates/emelino-cli/tests/source_tasks.rs)は両方のエラーの内容とヒープの解放を検査する。

## 入力境界と対応先の読み方

`records` の `id` が上流の定義、`signature` が型・形状、`adapter` が
[変換関数](../../crates/emelino-cli/src/upstream_adapter.rs)、`target` が独自 IR の対応先である。
異なる型・形状は `target_signature` に示した。旧表と共通の ID は
`legacy_scope` と `legacy_role` から旧観測を参照できる。現行での動作は `handling` で区別する。

| `handling` | 件数 | 意味 |
| --- | ---: | --- |
| `project` | 411 | 同名の型・演算・フィールドまたは明示した対応先に変換。`Module` は `Program`、`Module.core` は `Definitions` になる。 |
| `require_flow` / `reject_stage` | 3 / 4 | `Module.stage` と `Stage` で `Flow` を要求し、後続4段階を拒否する。 |
| `reject_metadata` | 7 | 上記の Heap IR 専用情報。 |
| `reject_if_present` / `reject_if_true` | 6 / 1 | `Function.env`、`Stmt::Let` の後段用の枝と `Suspend` 各項目、`Function.defects` の有効化を拒否する。 |
| `reject_residual` | 25 | 未変換のソース組み込み8種、後段の runtime 操作6種、`Unwind`・`Dup`・`Drop`・`EnvGet`・`MakeClosure` とそのフィールドを拒否する。通常のクロージャは `Value::Closure` で扱う。 |
| `normalize_raw` | 3 | 旧表で `reject` だった `OnFail::Handle` と2フィールドは、現行では raw IR の局所ハンドラとして検査・正規化する。 |
| `omitted` | 2 | `Term::Defect.1` の assert 位置文字列は保存せず、メッセージのみ渡す。`FiberOp::CauseRaise.fails` のフラグは保持せず、[失敗経路の正規化](../../crates/emelino-cli/src/upstream_adapter/cause.rs)で処理する。 |

独自 IR 472件の内訳は現行の対応先445件、廃止後の raw 互換3件、照合範囲の外にある24件
（`owned_only`。型表、派生情報、エクスポート設定など）である。
`target` がある項目でも残存した後段命令は拒否対象になり得る。
`target: null` の17件は段階・メタデータの検査または省略に該当する。

## 再現方法

Cargo のキャッシュに固定依存がそろった状態でリポジトリ直下から実行する。

```sh
python3 tools/check_ir_coverage.py
cargo test --locked --offline -p emelino-cli --test reused_pipeline retains_every
```

[照合スクリプト](../../tools/check_ir_coverage.py) は `cargo metadata --offline --locked` で
5個の Emela パッケージの版と revision を検査し、その checkout を
[独立した syn ツール](../../tools/ir-inventory/src/main.rs)で読む。
スナップショット8ファイルの保存時 SHA-256、旧 ID と役割、上流と対応先の宣言・フィールド型、
アダプタの variant 対応、参照先の実装関数・試験関数の存在を照合する。
この静的検査だけでは意味の同一性や実行経路の網羅を判定できない。

通常は旧表に配列の9定義を足して v0.27.0 を復元する。
その版の checkout があれば `python3 tools/check_ir_coverage.py --previous-root /path/to/emela-v0.27.0`
で全437件の形状も照合できる。差分をレビューしてから `--write` でこの版の JSON を再生成する。
固定表、旧台帳、過去の検証結果は書き換えない。
