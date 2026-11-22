#!/bin/bash
# ============================================================================
# 自动浇花系统 —— ESP32 QEMU 一键仿真
#
# 用法（请在 Terminal 中运行；Trae/IDE 内嵌终端可能因沙箱导致 QEMU 崩溃）：
#   bash tools/qemu-sim.sh           # 编译 sim 固件 + 跑完整 90s 仿真时间轴
#   bash tools/qemu-sim.sh --keep    # 跑完不退出，串口实时打到终端（Ctrl-C 退出）
#
# 前置条件（首次使用需准备，详见 README.md「QEMU 仿真环境」一节）：
#   1. espup 安装的 Xtensa Rust 工具链（~/export-esp.sh）
#   2. Espressif QEMU (esp_develop_9.2.2) 安装在 ~/dev/.tools/qemu/pkg
#      （含 ROM 文件 share/qemu/esp32-v3-rom.bin）
#   3. pixman 真库 + gcrypt 桩库在 ~/dev/.tools/qemu/lib
# ============================================================================
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
QEMU_HOME="$HOME/dev/.tools/qemu"
QEMU_BIN="$QEMU_HOME/pkg/bin/qemu-system-xtensa"
OUT="/tmp/auto-watering-qemu"
DURATION=90   # 仿真时长：85s 时间轴（覆盖全部保护分支）+ 启动余量

[ -x "$QEMU_BIN" ] || { echo "未找到 QEMU：$QEMU_BIN（安装方法见 README.md）"; exit 1; }
[ -f "$HOME/export-esp.sh" ] || { echo "未找到 ~/export-esp.sh（先跑 espup install）"; exit 1; }
# shellcheck disable=SC1091
source "$HOME/export-esp.sh"
export DYLD_LIBRARY_PATH="$QEMU_HOME/lib"

mkdir -p "$OUT"

echo "==> [1/3] 编译 sim 固件（虚拟传感器，无 ADC/GPIO）"
cd "$ROOT/firmware"
# ESP_HAL_CONFIG_MIN_CHIP_REVISION=0：QEMU 的 esp32 机型是 v0.0，
# 默认镜像要求 v3.0+ 会被 bootloader 拒载
ESP_HAL_CONFIG_MIN_CHIP_REVISION=0 "$HOME/.cargo/bin/cargo" +esp build --release --features sim

echo "==> [2/3] 生成合并 flash 镜像（bootloader + 分区表 + 应用）"
"$HOME/.cargo/bin/espflash" save-image \
  --chip esp32 --merge --min-chip-rev 0.0 --flash-size 4mb \
  "$ROOT/target/xtensa-esp32-none-elf/release/watering-firmware" \
  "$OUT/flash-sim.bin"

echo "==> [3/3] 启动 QEMU（$DURATION 秒完整仿真时间轴）"
KEEP=0
[ "${1:-}" = "--keep" ] && KEEP=1

if [ "$KEEP" = "1" ]; then
  # 交互模式：串口直接打到当前终端
  exec "$QEMU_BIN" \
    -M esp32,graphics=off \
    -nographic \
    -drive file="$OUT/flash-sim.bin",if=mtd,format=raw
fi

rm -f "$OUT/serial.log" "$OUT/qemu.log"
"$QEMU_BIN" \
  -M esp32,graphics=off \
  -nographic \
  -monitor none \
  -serial file:"$OUT/serial.log" \
  -drive file="$OUT/flash-sim.bin",if=mtd,format=raw \
  < /dev/null > "$OUT/qemu.log" 2>&1 &
QEMU_PID=$!

# 等仿真跑完
sleep "$DURATION"
kill "$QEMU_PID" 2>/dev/null || true
wait "$QEMU_PID" 2>/dev/null || true

echo
echo "================ 固件串口输出（完整日志：$OUT/serial.log）================"
grep -E "^\[|GPIO26" "$OUT/serial.log" || cat "$OUT/serial.log"
echo "========================================================================="
