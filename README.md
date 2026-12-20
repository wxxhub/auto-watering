# 自动浇花系统（ESP32 + Rust）

当前固件版本 **v0.3.0**（即将发布 v0.4.0）。

分层架构，workspace 含两个 crate：

- **core**（`watering-core`）：纯控制逻辑，零硬件依赖。通过 trait 抽象时钟、湿度、
  水位、泵与持久化存储，实现湿度阈值、最小浇水间隔、单次最长浇水、每日次数上限、
  低水位保护、断电恢复不补浇。单元测试直接在 host 上跑：`cargo test -p watering-core`。
- **firmware**（`watering-firmware`）：基于 **esp-idf-svc 0.51**（std），为 ESP32
  实现 core 的各 trait，并叠加联网、网页、OTA、天气功能。

## 功能

- WiFi 联网：SSID/密码编译期注入，未设置则纯串口模式
- 设备状态网页 `http://<设备IP>:8080/`，每 5s 自动刷新
- JSON API：`GET /api/status`（湿度/水位/泵状态/今日次数/IP/天气/电池）
- OTA 双槽升级（ota_0/ota_1 各 1.9M），新镜像启动失败自动回滚旧版本
- IP 自动定位城市（免配置免 key）+ Open-Meteo 天气（免 key）；可用
  `WEATHER_LAT`/`WEATHER_LON` 编译期覆盖坐标
- 串口控制台：`ota <url>` / `status` / `reboot` / `fetch <url>`
- 电池电压监测：GPIO39 分压采样，按 3.0–4.2V 锂电曲线估算电量百分比
- 深度睡眠省电版：开发中

## 硬件接线（30pin DOIT ESP32 DevKit V1）

> 底板 v2.7（补光灯、扩展口、充放电板、USB 水泵 + 备份继电器、外壳按钮）的完整接线与装配见 [docs/hardware_v2.md](docs/hardware_v2.md)；防水外壳见 [enclosure/](enclosure/README.md)。下表为核心外设的 GPIO 分配。

| 外设 | 接线 | 说明 |
| --- | --- | --- |
| 土壤湿度传感器 | AOUT → **D33**（ADC1_CH5） | 12 位 ADC，11dB 衰减 |
| 水位开关（浮子） | → **D25** | 内部上拉；高=有水，低=缺水 |
| 水泵控制 | IN → **D26**：底板 MOS 管 Q2 栅极（备份：继电器模块 IN） | 高电平开泵，上电默认关 |
| OLED（SSD1306） | SDA → **D21**，SCL → **D22** | I2C 0x3C；不接屏自动降级为纯串口 |
| 电池电压采样 | BAT+ → 100kΩ → **VN 脚（GPIO39）** → 100kΩ → GND | 读数×2 即电池电压；未接线显示为空 |
| 水泵 | 5V USB 水泵插底板 J13；Q2 低边开关（备份继电器触点与 Q2 并联） | 水泵电流不进开发板 |
| 供电 | UPS 板（YB-UPS 类，18650/软包锂电，Type-C 充电）OUT 5V → ESP32 **VIN** | 停电时由锂电池续供 |
| 补光灯 | IO27 PWM → MOS 管 → 板载 USB-A 座 | 5V USB 植物灯 ≤1A |
| 光照传感器 | BH1750，I2C（与 OLED 共用 SDA/SCL），地址 0x23 | 固件待实现 |

> ⚠️ 模拟传感器只能接 **ADC1** 引脚（D32–D39）。**D2/D4/D12/D13/D14/D15
> 等 ADC2 引脚在 WiFi 开启时 ADC 不可用**，别把土壤/电池等模拟量接上去。
> 本项目 D25/D26 仅作数字 IO，不受此限制。

## 构建

```sh
# 1) Rust ESP 工具链（Xtensa fork）
cargo install espup espflash
espup install --targets esp32
source ~/export-esp.sh                 # 每个新 shell 都要 source

# 2) 中国镜像（首次构建需下载 ESP-IDF SDK 时必需）
export ESP_IDF_REPOSITORY=https://gitee.com/espressif/esp-idf.git
export IDF_MIRROR_PREFIX_MAP="https://github.com/espressif/esp-idf.git=https://gitee.com/espressif/esp-idf.git"
export PIP_INDEX_URL=https://pypi.tuna.tsinghua.edu.cn/simple

# 3) 编译固件（WiFi 凭据编译期注入，2.4G；不设置则纯串口模式）
cd firmware
WIFI_SSID=你的WiFi WIFI_PASS=密码 cargo build --release
```

烧录/升级三选一：

- USB：`cargo run --release`（runner 已配 `espflash flash --monitor`）
- 网页 OTA：在仓库根目录执行
  `espflash save-image --chip esp32 target/xtensa-esp32-espidf/release/watering-firmware watering-firmware.bin`
  生成镜像，放到局域网任意 HTTP 服务器，在设备网页 `/update?url=http://<主机>/watering-firmware.bin` 触发
- 串口 OTA：monitor 中输入 `ota http://<主机>/watering-firmware.bin`

## 校准

`firmware/src/main.rs` 中两个常量是占位默认值，需按实际传感器实测调整：

```rust
const MOISTURE_RAW_DRY: u16 = 3500;   // 探头完全干燥时的 ADC 原始值
const MOISTURE_RAW_WET: u16 = 1500;   // 探头完全浸水时的 ADC 原始值
```

固件运行时每 2s 在串口打一行状态，如
`[  30s] state=Idle moisture=0.45 level=Normal count=0`。
把探头晾干/泡水，对照日志中的 moisture 读数修正上面两个常量即可。

浇水策略（湿度阈值 0.30、最小间隔 1h、单次最长 30s、每日上限 5 次）在
`core/src/lib.rs` 的 `WateringConfig` 中调整，改完在 host 上 `cargo test` 验证。
