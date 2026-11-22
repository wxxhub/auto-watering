# 自动浇花系统（ESP32 + Rust）

分层的自动浇花项目：**纯控制逻辑**（`core`）与**硬件访问**（`firmware`）解耦，
控制逻辑可在没有硬件的情况下在 host 上跑单元测试与时间线仿真。

## 目录结构

```
auto-watering/
├── Cargo.toml              # workspace 根（resolver=2，members: core + firmware）
├── Cargo.lock
├── wokwi.toml              # Wokwi 仿真配置（指向编译出的 ELF）
├── diagram.json            # Wokwi 电路图：电位器→GPIO34、按钮→GPIO25、LED→GPIO26、OLED→I2C
├── core/                   # 纯控制逻辑，不依赖硬件（no_std 兼容）
│   ├── Cargo.toml          #   features: default = ["std", "sim"]；固件侧用 default-features=false
│   └── src/
│       ├── lib.rs          #   HAL trait + 配置 + 状态机 Controller + mocks + 单元测试
│       └── main.rs         #   host 仿真二进制 watering-sim（假时钟 + 预设读数序列）
├── firmware/               # ESP32 固件（esp-hal / no_std）
│   ├── Cargo.toml          #   feature `sim`：虚拟传感器模式（QEMU 用）
│   ├── rust-toolchain.toml #   channel = "esp"（由 espup 提供的 Xtensa 工具链）
│   ├── .cargo/config.toml  #   target = xtensa-esp32-none-elf，runner = espflash
│   └── src/main.rs         #   实现 core 的 HAL trait（ADC 湿度 / GPIO 水位 / GPIO 泵）
└── tools/
    ├── qemu-sim.sh                # 一键 QEMU 仿真（编译 sim 固件 + 跑完整时间轴）
    └── qemu-sim-sample-output.log # 一次成功运行的完整串口日志样例
```

## 分层设计

- **core crate（`watering-core`）**：硬件无关。通过 trait 抽象外设——
  `Clock`、`SoilMoistureSensor`、`WaterLevelSensor`、`Pump`、`NonVolatileStorage`。
  `Controller::update()` 每周期读传感器并驱动 `Idle ↔ Watering` 状态机，实现：
  湿度阈值判断、最小浇水间隔、单次最长浇水时间、每日浇水次数上限、
  水位低保护、**断电恢复后不补浇**（不持久化"正在浇水"状态，开机即 Idle、默认关泵）。
- **firmware crate（`watering-firmware`）**：为 ESP32 实现上述 trait，完成
  ADC/GPIO 初始化，主循环以固定周期调用 `controller.update()`。

## 跑仿真（无硬件）

三层验证，按成本从低到高：

```sh
# ① 单元测试（9 个用例：阈值/间隔/最长单次/每日上限/低水位/断电不补浇/跨天重置…）
cargo test -p watering-core

# ② 时间线仿真（假时钟 + 预设湿度序列，打印泵指令）
cargo run -p watering-core --bin watering-sim
```

③ **固件引脚级仿真（Wokwi，能同时看 ADC + GPIO）**：

```sh
# 先编译出 ELF（Wokwi 读取 ELF，不是 .bin；注意用默认构建，不要带 sim feature）
source ~/export-esp.sh
cd firmware && cargo build --release && cd ..

# 在 VS Code 中打开仓库根目录（wokwi.toml 与 diagram.json 已就位）
# 安装扩展 "Wokwi for VS Code" → F1 → "Wokwi: Request a new License"（个人用途免费）
# F1 → "Wokwi: Start Simulator"
```

`diagram.json` 的接线（与真机一致，只是换成可拖动的元件）：

| 元件 | 接到 | 模拟的实物 |
| --- | --- | --- |
| 电位器 SIG | GPIO34 | 土壤湿度传感器（**拧大 = 更干**） |
| 按钮 | GPIO25 → GND | 浮子开关（**按下 = 缺水**） |
| LED + 220Ω | GPIO26 | 泵/继电器（亮 = 开泵） |
| SSD1306 OLED（I2C 0x3C） | SDA=GPIO21 / SCL=GPIO22 / VCC=3V3 | 状态屏（可选） |

预期现象：串口打印 `[boot] controller ready`；把电位器拧过约 70%（算出的湿度 < 0.30）后，
LED 亮 + 串口 `[pump] ON`；30s 后自动灭 + `[pump] OFF`（单次最长保护）；
随后 1 小时内即使土一直干也不会再浇（最小浇水间隔）。
按住按钮（水位=低）再让土变干，泵**不会**启动（低水位保护）。

**OLED 状态屏**（已编入真机固件，没接屏自动降级为纯串口）：

```text
AUTO-WATERING
M [▓▓▓░░░░░░] 62%     ← 湿度条 + 百分比，拧电位器实时变
WATER:OK   PUMP:OFF   ← 水位/泵状态
CNT:2/5                ← 今日已浇次数 / 每日上限
```

Wokwi 的限制：电位器是理想分压，给不出真实土壤的湿度曲线；继电器延时、
水泵流量、水锤、电源跌落都不模拟。

④ **全链路 QEMU 仿真（真 bootloader → 真固件 → 虚拟传感器，已在本机跑通）**：

```sh
# 一条命令：编译 sim 固件 + 生成 flash 镜像 + QEMU 跑完 90 秒完整时间轴
bash tools/qemu-sim.sh

# 或者交互模式（串口实时输出，Ctrl-C 退出）
bash tools/qemu-sim.sh --keep
```

因为 QEMU（Espressif fork）**不支持 ADC 和 GPIO matrix**（官方支持矩阵见
<https://github.com/espressif/esp-toolchain-docs/blob/main/qemu/README.md>），
固件提供 `sim` feature：传感器/泵换成脚本化虚拟设备（按开机时间输出预设曲线），
**控制器代码与保护逻辑和真机固件完全同一份**。90 秒内验证全部保护分支：

| 时间 | 事件 | 验证的保护 |
| --- | --- | --- |
| 5s | 湿度 0.25 < 0.30 → `PUMP ON` | 湿度阈值触发 |
| 8s | 强制 `PUMP OFF`，count=1 | 单次最长浇水时间（3s） |
| 8–22s | 土持续干但不开泵 | 最小浇水间隔（15s） |
| 23s | `PUMP ON` | 间隔已过，二次触发 |
| 25s | 水位 Low → 立即 `PUMP OFF`，count=2 | 低水位保护 |
| 46s+ | 水位恢复、土更干（0.05）也不再浇 | 每日上限（2 次） |

完整真实输出见 [tools/qemu-sim-sample-output.log](tools/qemu-sim-sample-output.log)。

### QEMU 仿真环境（本机已装好）

```
~/dev/.tools/qemu/
├── pkg/                      # Espressif QEMU esp_develop_9.2.2 (aarch64-apple-darwin)
│   ├── bin/qemu-system-xtensa
│   └── share/qemu/           # esp32-v3-rom.bin 等 ROM（QEMU 启动必需）
└── lib/
    ├── libpixman-1.0.dylib   # 真库（Homebrew bottle 匿名拉取，QEMU 图形栈依赖）
    ├── libgcrypt.20.dylib    # 桩库（gcry_check_version/gcry_randomize 真实现）
    └── libSDL2-2.0.0.dylib   # 桩库（无头模式不会真正调用）
```

安装来源：GitHub `espressif/qemu` release `esp-develop-9.2.2-20260417` 的
`qemu-xtensa-softmmu-*-aarch64-apple-darwin.tar.xz`；pixman 来自
`ghcr.io/homebrew/core/pixman` bottle（匿名 token 拉取，未安装 Homebrew）。

踩过的三个坑（都已在固件/脚本中解决，供复现参考）：

1. **芯片版本不匹配**：QEMU 的 esp32 机型是 v0.0，而 esp-hal 1.x 默认在镜像头
   写入 `min_chip_rev_full=300`（v3.0），bootloader 直接判 "not bootable"。
   解决：构建时 `ESP_HAL_CONFIG_MIN_CHIP_REVISION=0`，生成镜像时
   `espflash save-image --min-chip-rev 0.0`。注意镜像 SHA256 覆盖整个镜像
   （含 header），手改 header 字节会触发 "Image hash failed"，必须重新生成。
2. **FPU 未使能**：QEMU 直启路径下 CPENABLE=0，固件第一条浮点指令
   （`lsi`）陷入 EXCCAUSE=32（CoprocessorDisabled）异常死循环，
   现象是串口停在 `[boot] controller ready` 后无输出。解决：固件入口
   显式 `wsr.cpenable`（见 [firmware/src/main.rs](firmware/src/main.rs)）。
3. **macOS 无 Homebrew 跑官方 QEMU 包**：二进制链接 pixman/SDL2/gcrypt。
   pixman 桩会在 esp_rgb 初始化时崩溃（占位 surface 渲染需要真实现），
   必须用真库；gcrypt 桩需真实现 `gcry_check_version`（版本字符串）和
   `gcry_randomize`（guest 的 RNG 外设读一次调一次，还必须真填随机字节）。

## 装工具链、上板

本机需要安装 Espressif 的 Xtensa Rust 工具链（`esp32` 是 Xtensa 架构，不能用上游 rustc 直接编译）：

```sh
# 1. 安装 espup 工具链管理器
cargo install espup

# 2. 安装 ESP32 (Xtensa) 工具链（会下载 esp fork 的 rustc + llvm）
espup install --targets esp32
source ~/export-esp.sh        # 每次新 shell 需要（设置 PATH/LIBCLANG_PATH 等）

# 3. 烧录工具
cargo install espflash

# 4. 编译固件（firmware/.cargo/config.toml 已配好 target 与链接脚本）
cd firmware
cargo build --release

# 5. 无板验证镜像可生成
espflash save-image --chip esp32 \
  ../target/xtensa-esp32-none-elf/release/watering-firmware fw.bin

# 6. 插上板子后烧录并查看串口日志（config.toml 里 runner 已配好）
cargo run --release
```

> 目标 `xtensa-esp32-none-elf` 对应经典 ESP32。若改用 ESP32-C3（RISC-V），
> 目标换成 `riscv32imc-esp-espidf` 且 esp-hal feature 换成 `esp32c3`，接线 pin 号也要改。

## 接线对应关系

| 功能 | ESP32 引脚 | 外设 | 说明 |
| --- | --- | --- | --- |
| 土壤湿度（模拟量） | GPIO34 (ADC1_CH6) | 土壤湿度传感器 AO | 12 位 ADC；`MOISTURE_RAW_DRY/WET` 需标定 |
| 水位（数字量） | GPIO25 | 浮子开关 | 上拉输入；高=正常，低=缺水 |
| 泵/电磁阀 | GPIO26 | 继电器模块 IN | 高电平开泵，上电默认关 |
| OLED 状态屏（可选） | GPIO21 (SDA) / GPIO22 (SCL) | SSD1306 128x64，I2C 0x3C | 没接屏时固件自动降级为纯串口输出 |

> 引脚在 [firmware/src/main.rs](firmware/src/main.rs) 顶部常量定义，可按实际接线改。

## esp-hal vs esp-idf-hal 的选择

本项目选 **esp-hal（no_std）**：

- 需求只有 ADC + GPIO + 定时，无 Wi-Fi/BLE、无文件系统，no_std 完全够用；
- esp-hal 是 Espressif 官方维护的裸机 HAL，体积小、启动快、不依赖 ESP-IDF；
- 代价：没有现成的 NVS。当前固件用 RAM 存储 `PersistedState`（重启丢失每日计数）。
  若需要断电保持计数，建议两条路：(1) no_std 下用 `esp-storage` 驱动 flash 分区自实现 NVS；
  (2) 改用 esp-idf-hal + esp-idf-svc，直接拿 IDF 的 NVS API。trade-off 是后者二进制更大、
  需额外装 ESP-IDF SDK。

## 模拟环境的诚实结论

能仿真什么、不能仿真什么，依据如下：

- **QEMU（Espressif fork）**：支持 CPU/内存/UART/GPIO strap/SPI flash/eFuse/定时器等，
  但**不支持 ADC、GPIO matrix/IOMUX、Wi-Fi、BT、I2C、SPI、RMT**
  （见 <https://github.com/espressif/esp-toolchain-docs/blob/main/qemu/README.md> 的支持矩阵）。
  → 引脚级交互在 QEMU 里跑不了；但用固件的 `sim` feature（虚拟传感器替代 ADC/GPIO），
  可以在 QEMU 里跑 **bootloader → 固件启动 → 控制器状态机 → 全部保护分支** 的完整链路
  （本机已装 Espressif QEMU 9.2.2 并跑通，见上文 ④）。
- **Wokwi**：支持 ESP32 全系列的引脚级电路仿真（含 ADC、GPIO），也支持 Rust 固件，
  但**在线编译已下线**——必须本地编译出 ELF，再用 Wokwi for VS Code 加载仿真
  （见 <https://docs.wokwi.com/vscode/project-config>）。需装扩展并激活许可证
  （个人用途免费，需登录 Wokwi 账号），这一步必须在浏览器里人工确认，脚本无法代办。
- **host 侧纯软件仿真**（本仓库默认路径）：控制逻辑、状态机、时序边界条件全部可在
  `cargo test` 与 `watering-sim` 中验证，这是无硬件阶段**推荐的主验证路径**。

**能仿真**：控制逻辑正确性（阈值/间隔/上限/低水位/断电不补浇）、时序、GPIO 电平变化（host mock 或 Wokwi）、完整启动链路（QEMU + sim feature）。
**不能仿真**：ADC 土壤湿度的真实物理曲线与漂移、继电器/水泵的实际流量与响应延迟、
电磁阀水锤效应、电源噪声。这些只能上真实硬件标定。

**推荐验证路径**：
1. host 侧 `cargo test` + `cargo run --bin watering-sim` 验证全部控制策略（现在就能做）；
2. Xtensa 工具链编译固件（已验证）；
3. `bash tools/qemu-sim.sh` 在 QEMU 里跑完整固件链路（已验证）；
4. 想跑引脚级仿真：本地编译后用 Wokwi for VS Code 加载（可选）；
5. 最终上真实 ESP32 开发板 + 传感器标定 ADC 的干湿读数。

## 已验证（本机 macOS arm64）

```
$ rustc -V
rustc 1.99.1 (58cf8f9c3 2026-10-13)
$ cargo -V
cargo 1.99.1 (5f94df478 2026-08-27)
```

`cargo test -p watering-core` 真实输出：

```
running 9 tests
test tests::low_water_during_watering_stops_immediately ... ok
test tests::day_rollover_resets_count ... ok
test tests::low_water_blocks_watering ... ok
test tests::min_interval_prevents_repeat ... ok
test tests::power_loss_does_not_resume_watering ... ok
test tests::daily_limit_enforced ... ok
test tests::starts_watering_when_dry_and_stops_when_wet ... ok
test tests::max_single_water_time_cuts_off ... ok
test tests::moisture_above_threshold_does_not_water ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

`cargo run -p watering-core --bin watering-sim` 真实输出：

```
=== 自动浇花仿真 ===
阈值=0.30, 最小间隔=60s, 单次最长=15s, 每日上限=5
--------------------------------------------------------------------------------
   时间(s) |       湿度 |     水位 |        状态 | 动作
--------------------------------------------------------------------------------
       0 |     0.80 | Normal |      Idle | -
      10 |     0.78 | Normal |      Idle | -
      20 |     0.75 | Normal |      Idle | -
      30 |     0.70 | Normal |      Idle | -
      40 |     0.55 | Normal |      Idle | -
      50 |     0.45 | Normal |      Idle | -
      60 |     0.38 | Normal |      Idle | -
      70 |     0.31 | Normal |      Idle | -
      80 |     0.25 | Normal |  WATERING | >>> 开泵 PUMP ON
      90 |     0.20 | Normal |  WATERING | -
     100 |     0.15 | Normal |      Idle | <<< 关泵 PUMP OFF
     110 |     0.50 | Normal |      Idle | -
     120 |     0.40 | Normal |      Idle | -
     130 |     0.35 | Normal |      Idle | -
  ⚠ 水位变低 → 启用低水位保护（后续即使土干也不浇水）
     140 |     0.30 |    LOW |      Idle | -
     150 |     0.25 |    LOW |      Idle | -
     160 |     0.20 |    LOW |      Idle | -
     170 |     0.15 |    LOW |      Idle | -
--------------------------------------------------------------------------------
仿真结束：每日计数=1, 上次浇水=Some(100s)
```

> 注：固件编译**已在本机验证通过**（esp-hal 1.2.2 + Xtensa Rust 1.97 nightly）。
> 验证输出：
>
> ```
> $ cd firmware && cargo build --release
>    Compiling watering-firmware v0.1.0 ...
>     Finished `release` profile [optimized] target(s) in ...
>
> $ file ../target/xtensa-esp32-none-elf/release/watering-firmware
> ELF 32-bit LSB executable, Tensilica Xtensa, version 1 (SYSV), statically linked
>
> $ espflash save-image --chip esp32 <elf> /tmp/watering-fw.bin
> Chip type:         esp32
> App/part. size:    99,392/4,128,768 bytes, 2.41%
> Image successfully saved!
> ```
>
> 关键坑（已在配置中解决）：esp-hal 1.x 的 ADC/delay 在 `unstable` feature 下；
> 需要 `-Tlinkall.x` 链接 esp-hal 生成的内存布局脚本；
> espflash 要求固件包含 `esp_bootloader_esp_idf::esp_app_desc!()` 描述符。

QEMU 全链路仿真**已在本机验证通过**（`bash tools/qemu-sim.sh`，完整日志见
[tools/qemu-sim-sample-output.log](tools/qemu-sim-sample-output.log)）：

```
I (889) boot: Loaded app from partition at offset 0x10000
[boot] auto-watering firmware starting
[sim] 虚拟传感器模式（无 ADC/GPIO）
[boot] controller ready, entering loop
[   0s] state=Idle moisture=0.80 level=Normal count=0
[   4s] state=Idle moisture=0.80 level=Normal count=0
[sim] GPIO26 -> HIGH (泵开)
[   5s] PUMP ON  moisture=0.25
[sim] GPIO26 -> LOW (泵关)
[   8s] PUMP OFF moisture=0.25 count=1        # 单次最长 3s 强制切断
[  22s] state=Idle moisture=0.25 level=Normal count=1   # 间隔保护期内不开泵
[sim] GPIO26 -> HIGH (泵开)
[  23s] PUMP ON  moisture=0.05                # 最小间隔已过，二次开泵
[sim] GPIO26 -> LOW (泵关)
[  25s] PUMP OFF moisture=0.05 count=2        # 水位变低，立即停泵
[  26s] state=Idle moisture=0.05 level=Low count=2
[  46s] state=Idle moisture=0.05 level=Normal count=2   # 水位恢复
[  96s] state=Idle moisture=0.05 level=Normal count=2   # 每日 2 次已满，不再浇
```
