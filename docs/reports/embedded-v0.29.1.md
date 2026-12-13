# Emela v0.29.1 移行後の組み込み試験

Emela の固定リビジョンは `2ab6892a176ba81993d152083c062cc4febcfa05`。
[サンプル](../../examples)と[共通シナリオ](../../tests/embedded/scenarios)では
周辺機器を `gpio <- Gpio.Gpio` のように束縛し、LSM9DS1 のハンドラーの
`init` では `Self` で初期値を構築する。サンプルは LSM9DS1 の I2C 版と SPI 版を含む
10構成で既定設定と `--core-opt` の両方の C 生成に成功した。
各設定で保存入力を再生し、生成した C とヘッダーのバイト一致を確認した。
LSM9DS1 の待ち時間は `Delay.BoardDelay` が外部関数を呼ぶ。
STM32F446 向けに I²C 版と SPI 版をビルドし、I²C 版は
[Renode 試験](../../examples/lsm9ds1/test_renode.py)で5サンプルと UART の出力が一致した。

nRF52 では [UART](../../tests/embedded/ports/nrf52/test_uart.py) のリング境界・復旧など20項目と
[SPI と TWI](../../tests/embedded/ports/nrf52/test_recovery.py) の通信復旧など22項目が Renode で成功した。
これらは下記の共通シナリオ集計とは別に実行した。

## Arm 4ボードの結果

`arm-none-eabi-gcc` 10.3.1 と各 SDK を使い、`-Os` で全21構成のファームウェアを
ビルドした。エミュレーター実行は13件が `passed`、8件が `model_limited` だった。
実機での検証は行っていない。

| ボード | SDK | ビルド成功 | 実行成功 | モデル制約 |
| --- | --- | ---: | ---: | ---: |
| NUCLEO-F446RE | STM32CubeF4 1.28.3 | 7 | 7 | 0 |
| Arduino Nano 33 BLE | nrfx 3.2.0、CMSIS 5.9.0 | 4 | 4 | 0 |
| Raspberry Pi Pico | Pico SDK 2.3.1 | 5 | 2 | 3 |
| Raspberry Pi Pico 2 | Pico SDK 2.3.1 | 5 | 0 | 5 |

Renode 1.16.1 では NUCLEO の GPIO、UART、SPI、I2C、4ドライバー同時使用と、
Nano の GPIO コールバック、周辺機器の契約試験を確認した。
両ボードで BMP180 と MT25Q のシナリオも成功した。
NUCLEO の BMP180 には[ターゲット定義](../../tests/embedded/targets/nucleo-f446re.json)
で指定された I2C コントローラーモデルを使用した。

## Pico のモデル制約

picotool 2.3.1、Node.js 24.21.0、[固定版の rp2350js](../../tests/rp2350js/dependency.json)
で実行した。下表の番号はファームウェアの失敗した検査 ID を表す。

| シナリオ | Pico | Pico 2 |
| --- | --- | --- |
| GPIO | 出力、入力、割り込み成功 | 出力と割り込みを確認できず（2） |
| UART | 割り込み受信で Overrun（9701） | 同左 |
| SPI | 8/16 bit 転送と CS 成功 | 転送成功。CS 出力を確認できず |
| I2C | バスの転送開始前に Timeout（10001） | 同左 |
| 4ドライバー同時使用 | UART 割り込み受信で停止（9701） | GPIO と UART に制約（2、9701） |

両ボードの[素の SDK プログラム](../../tests/rp2350js/baseline/main.c)を再実行し、
UART と I2C の状態レジスターが `0xffffffff` を返す現象と、
Pico 2 の GPIO 出力・割り込みの制約を再現した。検査結果、観測値、実行命令数は
[既存の記録](../../tests/rp2350js/model-limitations.json)と一致した。
この記録では構文を移行した Emela ソース5件の SHA-256 だけを更新した。
[判定条件](../../tests/rp2350js/limitations.py)は維持し、分類の回帰試験16件が成功した。

UART の割り込み送受信とその後のタイムアウト処理、I2C のバス通信、同時使用試験の
UART 停止後に続く SPI と I2C は動作未確認。各モデルの制約の詳細は
[Pico の検証記録](../embedded/pico/validation.md)を参照。

## 再実行

[組み込み開発環境](../embedded/README.md)と[Pico の SDK・エミュレーター](../../tests/rp2350js/README.md)
を用意し、リポジトリ直下で実行する。`tools/test_embedded.py` は各シナリオの
ビルドと実行の結果を別々に `out/embedded/<board>/Os/<scenario>/report.json` に保存する。

```sh
cargo build --locked -p emelino-cli
python3 tests/rp2350js/baseline.py --board raspberry-pi-pico
python3 tests/rp2350js/baseline.py --board raspberry-pi-pico-2
python3 tests/firmware/test_pico_classification.py
python3 tools/test_embedded.py --board nucleo-f446re
python3 tools/test_embedded.py --board arduino-nano-33-ble
python3 tools/test_embedded.py --board raspberry-pi-pico
python3 tools/test_embedded.py --board raspberry-pi-pico-2
```

## ESP32-C3

ESP32-C3-DevKitM-1-N4X の `esp32c3_smoke` は ESP-IDF 5.4.1、
RISC-V GCC 14.2.0、`-Os` でビルドし、Renode 1.16.1 で成功した。
チェック3件、失敗0件、GPIO の出力ビットは 128、ボード側の失敗は0件だった。
[指定の外部モデルと ROM](../../tests/embedded/ports/esp_idf/dependency.json)で
ROM 初期化後に ELF を起動した。フラッシュからの起動と実機の配線は未検証。

[ESP32-C3 のセットアップ手順](../embedded/esp32c3/README.md)で SDK とモデルを用意し、
`python3 tools/test_embedded.py --board esp32-c3-devkitm-1-n4x` で再実行できる。
Arm 版との合計は5ボード、ビルド成功22件、実行成功14件、モデル制約8件となる。

## 追加試験で確認した Queue、Semaphore、Task.Group の動作

上の22構成とは別に、NUCLEO-F446RE と Arduino Nano 33 BLE で同じ非同期プログラムを実行した。
受信タスクが許可を1個取得し、空のキューで待つ。もう1つのタスクを `join` して受信側に
実行機会を与え、空き許可数が0であることを確認する。送信側が41を渡すと、受信側は
許可数を加えて42を返す。受信タスクの終了後に、空き許可数が1、キューの長さが0に戻れば
`main` は0を返す。

### プログラムと設定

`main.emel`

```emel
import Std.Queue.{Queue, QueueClosed}
import Std.Semaphore.{Semaphore}
import Std.Task

pub fn main() -> Int uses { Async } {
  with q = Queue[Int](capacity: 1), s = Semaphore(permits: 1), tasks = Task.Group {
    reader = tasks.start(|| with p = s.Permits(n: 1) {
      n = q.take() escape { QueueClosed -> 0 }
      n + p.count()
    })
    turn = tasks.start(|| 1)
    turn.join()
    held = s.available() == 0
    sent = q.try_offer(41)
    result = reader.join()
    if held && sent && result == 42 && s.available() == 1 && q.size() == 0 {
      0
    } else { panic("sync check failed") }
  }
}
```

`target.json`

```json
{
  "entry": "main",
  "exports": [{"function": "main", "symbol": "sync_main"}],
  "heap_bytes": 16384,
  "fiber_capacity": 6,
  "frame_capacity": 16,
  "frame_bytes": 1024
}
```

### 測定結果

Arm GCC 10.3.1、`-Os`、Renode 1.16.1 を使用した。各ボードの Flash に BIN を配置し、
CPU リセットからエミュレーター内で1秒実行した。PC、SP、VTOR は手動設定していない。
表のフラグは左から `emela_board_completed`、`emela_board_failures`、
`emela_board_boot_initialized` の値。

| ボード | Flash 使用量（バイト） | 静的 RAM（バイト） | 送信値41 | 対照実験で送信値40 |
| --- | ---: | ---: | --- | --- |
| NUCLEO-F446RE | 18,544 | 33,448 | 1 / 0 / 1 | 0 / 1 / 1 |
| Arduino Nano 33 BLE | 18,796 | 33,448 | 1 / 0 / 1 | 0 / 1 / 1 |

どちらも固定ヒープを含む静的 RAM に加え、スタック用に16,384バイト、
ガード用に256バイトを予約した。`resources.json` の `system_allocator` は両方とも
`false`。数値はこの設定のプログラム全体の使用量で、個々の命令の追加コストは測定していない。

ファームウェアの起動処理は `main` の戻り値を保存しない。条件不一致のときは
`panic` で失敗をボードに伝え、送信値だけを40に変えた対照実験で両ボードの
失敗カウンターが1に増えることを確認した。同じ生成 C をホスト上で
`sync_main_start(&result)` から実行したところ、`emela_scheduler_run(64)` は
6ステップで完了し、送信値41の `result` は0、送信値40では `sync check failed` となった。

### 再実行

上の2ファイルを同じディレクトリに保存し、そのパスを `INPUT_DIR` に、Renode 実行ファイルの絶対パスを
`RENODE` に設定する。リポジトリ直下で次の手順を実行する。
[前回の配列試験](compiler-v0.27.0.json)の起動スクリプトを使い、出力先を一時ディレクトリへ変更する。
対照実験は `main.emel` の `q.try_offer(41)` を `q.try_offer(40)` に変更し、
生成する `runner.py` の期待値 `[1,0,1]` を `[0,1,1]` に変えて実行する。

```sh
export REPOSITORY_ROOT="$PWD"
export SMOKE_DIR="$(mktemp -d)"
target/debug/emelino build "$INPUT_DIR/main.emel" --config "$INPUT_DIR/target.json" \
    --out-dir "$SMOKE_DIR/generated"
python3 - <<'PY'
import json, os
from pathlib import Path
saved = json.loads(Path("docs/reports/compiler-v0.27.0.json").read_text())
runner = saved["array_firmware_renode_runner"].replace(
    "root/'out/v0270/array'/label", "Path(os.environ['SMOKE_DIR'])/label"
)
Path(os.environ["SMOKE_DIR"], "runner.py").write_text(runner)
PY
for pair in nucleo-f446re,nucleo arduino-nano-33-ble,nano
do
    board=${pair%,*}
    label=${pair#*,}
    python3 tools/build_firmware.py --board "$board" --optimization Os \
        --generated-dir "$SMOKE_DIR/generated" --output-dir "$SMOKE_DIR/$label/firmware"
    python3 "$SMOKE_DIR/runner.py" "$board" "$label"
done
```
