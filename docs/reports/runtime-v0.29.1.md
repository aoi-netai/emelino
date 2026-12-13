# Emela v0.29.1 移行時のコレクションと State の実測

Emela v0.27.0 と v0.29.1 の既定設定を比べると、6ケースすべてでヒープの確保回数、参照操作、
最大生存量が一致した。既定のままでも [Array.map、Recur、State の最適化](collections-state-optimization-2026-11-12.md)
が効いている。

v0.29.1 で `--core-opt` を付けた場合、[範囲を変換して配列化する式](../../benchmarks/runtime/cases/array_map_range.emel)
では中間リストが消えた。256 要素で確保回数は 771 回から 2 回、最大生存量は 49,280 から
1,152 バイトに減った。この効果はソースの形に依存する。

## 既定設定での移行前後

[同じ入力での時系列とヒープ計数](../../benchmarks/runtime/results/v0.29.1-migration.json)
から、1 呼び出しにかかった時間の中央値を µs で示す。入力の構築と結果の解放を含む。
各列は v0.27.0 → v0.29.1 の順で、ヒープの列は両版共通の値。

| 処理 | GCC `-Os` | GCC `-O2` | 確保回数 | 最大生存量（バイト） |
| --- | ---: | ---: | ---: | ---: |
| Array.map → fold、256 要素 | 16.711 → 16.709 | 11.820 → 11.797 | 259 | 17,536 |
| Array.fold、256 要素を32回 | 25.002 → 24.724 | 18.684 → 18.971 | 257 | 17,472 |
| Array.set、64 要素を10,000回更新 | 153.295 → 150.692 | 85.901 → 85.360 | 65 | 4,416 |
| List.map → fold、256 要素 | 57.635 → 56.912 | 44.922 → 45.387 | 770 | 49,280 |
| State.get / set、10,000回 | 103.615 → 105.433 | 67.561 → 66.641 | 6 | 464 |
| 範囲の List.map → Array.from_list → fold、256 要素 | 54.733 → 54.816 | 45.728 → 45.558 | 771 | 49,280 |

初回に同じ設定の State でも実行時期によるばらつきが大きかったため、両方の比較を全件再実行した。
各表と JSON は再実行時の値で、移行前後の中央値の差は全ケースで 2% 以内だった。
初回は最大で約 8% の差があり、2% を性能差の上限として扱うことはできない。

## v0.29.1 で Core 最適化を有効にした場合

[同じ v0.29.1 の CLI による比較](../../benchmarks/runtime/results/v0.29.1-core-opt.json)では、
範囲の List.map → Array.from_list → fold が `-Os` で約 114 倍、`-O2` で約 137 倍高速になった。
各列は既定設定 → `--core-opt` の順で、単位は µs。

| 処理 | GCC `-Os` | GCC `-O2` |
| --- | ---: | ---: |
| Array.map → fold | 19.087 → 18.479 | 12.681 → 12.375 |
| Array.fold の反復 | 25.391 → 24.879 | 18.734 → 18.821 |
| Array.set の反復 | 158.996 → 159.328 | 87.494 → 87.123 |
| List.map → fold | 66.498 → 65.065 | 50.935 → 50.922 |
| State.get / set | 105.751 → 105.488 | 66.585 → 65.565 |
| 範囲の List.map → Array.from_list → fold | 54.815 → 0.482 | 50.834 → 0.371 |

[配列を先に作る例](../../benchmarks/runtime/cases/array_pipeline.emel) と今回追加した例は、
同じ `x * 3 + seed` を同じ順序で畳み込む。後者は次の式を使う。

```emela
a = Array.from_list(List.map(List.range(0, n), |x| x * 3 + seed))
```

Core がこの式を `ArrayMapRange` に変換すると、生成 C が要素を直接配列に書く。
リストの確保と走査が不要になり、参照取得は 2,820 回から 1 回、解放操作は 3,591 回から 3 回に減った。
一方、通常の Array.map、Array の反復 fold、List.map、State は Core の有無で生成 C の SHA-256 が一致した。
Array.set は生成 C が変わったが、確保・参照回数と最大生存量は同じだった。
この結果はここで使った式に限る。`--core-opt` は実験用で、任意のプログラムについて
上流 Core の検証が成功する保証はない。

## 測定条件と検査

- 移行前は emelino `9a418ec` で Emela v0.27.0（`e2f46917`）を使った。
  移行後は同じコミットに v0.29.1（`2ab6892a`）の対応を加えた作業ツリーを使った。
  JSON の revision は計測時の HEAD を指す。コンパイラの識別には `before_compiler`、`after_compiler`
  と Core のフラグ、生成 C の SHA-256 を記録した。
- Ryzen 9 3900X、WSL2、CPU 10 に固定。GCC 11.4.0、C11、LTO なし、固定ヒープ 64 KiB。
  各比較で両版の生成 C を再コンパイルし、150 ms を目標に繰り返し数を校正した。
  ウォームアップ後、順序を入れ替えながら各7回計測した。
  既定設定の移行比較と Core フラグの比較は別々に実行したので、各表の同じ列内で比較する。
- 計時と独立した実行ファイルでヒープを調べた。最大生存量はヘッダーとアラインメントを含む。
  全ケース、全設定で呼び出し後の生存ブロック数と生存バイト数はともに 0 だった。
  6 ケース × 3 設定 × 2 最適化水準について、5 サイズ、4 初期値、各8回の計 5,760 回を
  [手書き C](../../benchmarks/runtime/reference.c)と照合した。
- v0.29.1 の既定設定と Core 有効の双方で ASan と UBSan の照合が計 576 回成功した。
  LeakSanitizer は無効にし、固定ヒープは上記の計数で検査した。
- [Arm のオブジェクト 72 件](../../benchmarks/runtime/results/v0.29.1-objects.json)は、
  Cortex-M0+ と Cortex-M4 向けに各設定を `-Os`、`-O2` でコンパイルした結果である。
  Cortex-M4 の `-Os` で範囲から配列を作るケースの text は、旧版 1,706、移行後 1,702、
  Core 有効 940 バイトだった。固定ヒープの予約量は変えておらず、全件で bss は 65,668 バイトだった。
  最終リンク後のファームウェアサイズやマイコンでの実行時間はこの計測の対象外とした。

## 再現手順

旧版の CLI を `9a418ec` から別ディレクトリにビルドして `OLD_CLI` に絶対パスを設定し、
今回のツリーで次を実行する。CPU 10 が使えない場合は同じ利用可能な CPU 番号を3箇所に指定する。

```sh
cargo build --locked --offline -p emelino-cli
set -- array_pipeline array_read array_update list_pipeline state array_map_range
python3 benchmarks/runtime/run.py --emelino "$OLD_CLI" --case "$@" --cpu 10 --output out/v027/results.json
python3 benchmarks/runtime/run.py --case "$@" --cpu 10 --output out/default/results.json
python3 benchmarks/runtime/run.py --core-opt --case "$@" --cpu 10 --output out/optimized/results.json
python3 benchmarks/runtime/compare.py --before out/v027/results.json --after out/default/results.json
python3 benchmarks/runtime/compare.py --before out/default/results.json --after out/optimized/results.json
python3 benchmarks/runtime/object_sizes.py out/v027/results.json out/default/results.json \
  out/optimized/results.json --output out/objects.json
for mode in default optimized; do
  ASAN_OPTIONS=detect_leaks=0:abort_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
    python3 benchmarks/runtime/validate.py --baseline "out/$mode/results.json"
done
```
