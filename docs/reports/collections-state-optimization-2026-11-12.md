# Array.map・Recur・Stateの最適化（2026-11-12）

`perf/collections-state-runtime`で3種類の最適化を実装した。
基準は前回の局所クロージャ最適化を含む`80742ae`、計測した実装は`4d15d5a`。
公開C ABIとBackendInputのschemaは変更していない。

## 実装

### Array.mapの中間List除去

Int→Intのmapを、出力Arrayへの直接構築に置き換える。
関数名に依存せず、map・map_from・reverse・reverse_ontoの4関数について、
型・変数・statement・分岐・loop・終端を照合する。
構造が一致した場合も、既知の終了するscalar演算・分岐だけを行うcallbackの関数pointerと環境を確認し、
一致したcallbackだけを高速な経路で実行する。

Call・Builtin・Loop・Div/Rem・failure・suspend・管理対象capture等を持つcallbackは従来の本体を使用する。
循環GC、またはcause/unwindによる中断処理が必要なモジュールにも適用しない。
出力を先に確保しても、callbackの副作用・heap利用・defectや既存cycle回収の順を変えないための制限である。
入力Arrayと必要なcallback環境は呼び出し中保持し、出力を別の領域へ順番に書き込む。

担当実装: [`lower/array_map.rs`](../../crates/emelino-compiler/src/backend/lower/array_map.rs)、
[`plan/array_map.rs`](../../crates/emelino-compiler/src/backend/plan/array_map.rs)、
[`emit/array_map.rs`](../../crates/emelino-compiler/src/backend/emit/array_map.rs)。
実装commit: `db1c8c8`。

### Recurの同一変数への参照操作除去

同期loopで`Operand::Var(v)`を同じslot `v`へ渡す場合、値と所有フラグを保持して
temporary・retain・release・再代入を省く。
他のslotは全temporaryのretain後に旧値をreleaseする順を保ち、交換や別名の寿命を維持する。
重複slotを持つ保存IRとsuspend関数には適用しない。

担当実装: [`terms/recur.rs`](../../crates/emelino-compiler/src/backend/emit/features/terms/recur.rs)。
実装commit: `92a3b9a`。

### State.get/setのInt cell借用

単一のInt cellをcaptureし、本体が1文のCellGet/CellSetとreturnだけである
同期・infallibleなclosureでは、環境が所有するcellを呼び出し中だけ借用する。
captureのretainと所有フラグ設定を省くため、cleanupでも借用したcellを解放しない。
update、管理対象cell、再入・解放・失敗・中断を含む処理は所有する経路を維持する。
名前によるState専用判定ではなく、型と実行本体の構造を検証する。

担当実装: [`capture_borrows.rs`](../../crates/emelino-compiler/src/backend/emit/capture_borrows.rs)、
[`functions.rs`](../../crates/emelino-compiler/src/backend/emit/functions.rs)。
実装commit: `c44b925`。

## 実装前後の交互計測

Ryzen 9 3900X / WSL2 / GCC 11.4.0、CPU 0、固定heap 64KiB、C11、LTOなし。
前後の生成Cを同じharnessで再コンパイルし、順序を入れ替えて各7 sampleを計測した。
1 sampleが150ms以上になるよう反復回数を校正し、warmup後の中央値を用いる。
時間は1呼び出しのµs。List/Arrayの構築・解放も含む。

| 処理 | `-Os` 前 → 後 | 高速化 | `-O2` 前 → 後 | 高速化 |
| --- | ---: | ---: | ---: | ---: |
| Array map → fold、256要素 | 54.506 → 15.941 | 3.42倍 | 40.033 → 11.782 | 3.40倍 |
| Arrayの反復fold、256要素×32回 | 86.010 → 22.232 | 3.87倍 | 42.862 → 16.879 | 2.54倍 |
| State get/set、10,000回 | 256.617 → 99.152 | 2.59倍 | 149.869 → 59.127 | 2.53倍 |
| List map → fold、256要素 | 60.633 → 57.998 | 1.05倍 | 46.985 → 44.141 | 1.06倍 |
| Array更新、64要素を10,000回 | 134.059 → 139.912 | 0.96倍 | 79.880 → 79.076 | 1.01倍 |

これは3つを組み合わせた結果である。Array pipelineにはmapとRecur、StateにはborrowとRecurの効果が含まれる。
Arrayの反復foldはArray.mapやStateを使用せず、Recurの変更による改善を観測している。

Array更新は改善せず、`-Os`では約4%遅くなった。
更新本体ではArray.setの結果を別の変数から渡すため、同一Varの省略条件に当たらない。
参照取得の削減も20,197 → 20,133回と小さく、更新本体の所有権受け渡しは残っている。

数値loop・Fibonacci・前回最適化したクロージャの3ケースは、前後の生成CのSHA-256が完全一致した。
全8ケースの保存BackendInputもbyte単位で一致しており、変更はbackendの生成結果に閉じている。

## 確保・参照・最大生存量

時間計測とは別のCで、同じ入力を1回実行して採取した。
参照操作は非NULLだけを数える。最大heap使用量は生存blockサイズの最大合計で、headerとalignmentを含む。
固定heap全体の予約量とは区別する。全ケースで呼び出し後の生存block数・使用byte数は0。

| 処理 | 確保回数 前 → 後 | 参照取得 前 → 後 | 解放操作 前 → 後 | 最大heap 前 → 後 |
| --- | ---: | ---: | ---: | ---: |
| Array map → fold | 771 → 259 | 2,821 → 516 | 3,592 → 775 | 35,008 → 17,536 byte |
| Arrayの反復fold | 257 → 257 | 8,802 → 578 | 9,059 → 835 | 17,472 → 17,472 byte |
| State get/set | 6 → 6 | 40,008 → 10,008 | 40,014 → 10,014 | 464 → 464 byte |
| List map → fold | 770 → 770 | 3,586 → 3,330 | 4,356 → 4,100 | 49,280 → 49,280 byte |
| Array更新 | 65 → 65 | 20,197 → 20,133 | 20,262 → 20,198 | 4,416 → 4,416 byte |

Array.mapの最大生存量は約半分になった。入力のList.range → Array.from_listの構築は残るため、
確保回数は0にはならず、手書きCとの差も残っている。

別途採った全ケースの`-O2`の手書きC比較では、Array pipelineが10.660µs対0.287µs、
Array反復foldが16.639µs対5.945µs、Stateが59.667µs対9.585µsだった。
前後の交互計測とは別の実行なので、絶対時間には差がある。

## 検証

- `cargo test --locked --offline --workspace`: **448件成功、失敗0、ignore 0**。
- `cargo clippy --locked --offline --workspace --all-targets -- -D warnings`、
  `cargo fmt --all --check`、`git diff --check`: 成功。
- 新規9テストは保存IR再生成一致、CのO0/O2実行を含む。
  [`array_map_optimization`](../../crates/emelino-cli/tests/array_map_optimization.rs)は確保259回、空/共有Array、未知callbackの順、
  名前変更と構造改変、副作用・管理対象出力・failure・division defect・cycles GC時の従来経路を検証する。
  [`recur_ownership`](../../crates/emelino-cli/tests/recur_ownership.rs)は参照回数、借用引数、交換/別名、共有更新、failure cleanupを検証する。
  [`state_borrow`](../../crates/emelino-cli/tests/state_borrow.rs)はget/setの一定参照数、update/Stringの所有、
  保存IRでcapture cellをCellNewに再定義したときの元state保持と回収を検証する。
- 全8ケース×Os/O2の2,560結果を手書きCと照合し、固定heapの回収も確認した。
- 最適化後の8ケースのASan/UBSanビルドで384結果の照合に成功。
  ptrace環境で起動しないLeakSanitizerは無効化し、固定heap回収は別カウンターで検査した。
- Array pipeline・反復fold・更新・StateをCortex-M0+ / Cortex-M4向けにOs/O2で前後ともコンパイルし、計32ビルドに成功。

Armオブジェクトのtext列はCortex-M4・OsでArray pipelineが1,670 → 1,274 byte、
Array反復foldが1,153 → 1,125 byte、Array更新が1,529 → 1,509 byte、Stateが1,528 → 1,488 byteだった。
各ケースのbssは65,668 byteのままで、設定したheap容量は自動縮小していない。
最終リンク後のファームウェアサイズ・マイコン実行時間は今回測定していない。

## 再現と生データ

実装前のCLIは`80742ae`、実装後は`4d15d5a`からビルドできる。
それぞれ別ディレクトリへ`run.py`で生成Cと結果を保存してから、`compare.py`で比較する。

```sh
python3 benchmarks/runtime/run.py --output out/runtime-after/results.json
python3 benchmarks/runtime/compare.py --before out/runtime-before/results.json \
  --after out/runtime-after/results.json --case list_pipeline array_pipeline array_read array_update state
ASAN_OPTIONS=detect_leaks=0 python3 benchmarks/runtime/validate.py \
  --baseline out/runtime-after/results.json
```

生データ: [実装後の全ケース](../../benchmarks/runtime/results/2026-11-12-collections-state-after.json)、
[前後の交互計測](../../benchmarks/runtime/results/2026-11-12-collections-state-comparison.json)、
[基準版のheap監査](../../benchmarks/runtime/results/2026-11-12-collections-state-before-audit.json)、
[ASan/UBSan](../../benchmarks/runtime/results/2026-11-12-collections-state-sanitizers.json)、
[Armオブジェクト](../../benchmarks/runtime/results/2026-11-12-collections-state-arm-size.json)、
[検証条件・source hash](../../benchmarks/runtime/results/2026-11-12-collections-state-validation.json)。
