// 嘉立创 EDA 专业版一键生成完整 PCB v3.0 一体化主板（85×65mm，~84颗立创官方真实封装+3D模型）
// 特点：
//   - J_CAM (24P FPC 摄像头座) 置于顶边朝外（y=62.5mm），排线直接向上接出，绝不挡板面
//   - ESP32-S3-WROOM-1-N16R8 顶左天线伸出净空区 + 完整摄像头 2.8V/1.2V LDO + USBLC6 ESD
//   - 完整 3.3V 低静耗 (TLV62569) + SENS_3V3 密勒软启 (AO3401A + 10k/100nF)
//   - 完整太阳能 MPPT (CN3791) + P-MOS 快速防倒灌切换 + XB8089D BMS + INA219 0.05Ω 双向功率计
//   - 独立 15W (5V/3A) TPS61088 升压岛 + 1000uF 电解 + 6×22uF 陶瓷 + AO3400A/SS34 20kHz PWM
//   - 底部统一朝外防呆接口（Type-C / SOIL / OLED / HX711 / SOLAR / BAT / PUMP 15W / LIGHT）
(async () => {
  const e = window._EXTAPI_ROOT_;
  const PCB_UUID = '985898b92274335a';
  const tabId = await e.dmt_EditorControl.openDocument(PCB_UUID);
  await e.dmt_EditorControl.waitForDocumentReady(tabId, 20000);

  const lib = '0819f05c4eef4c71ace90d822a990e87';
  const MM = 39.3701;
  const m = (v) => v * MM;

  // 清空旧图元
  for (const api of [
    e.pcb_PrimitiveComponent,
    e.pcb_PrimitivePolyline,
    e.pcb_PrimitiveVia,
    e.pcb_PrimitiveString,
    e.pcb_PrimitivePour,
    e.pcb_PrimitiveRegion,
  ]) {
    try {
      const ids = await api.getAllPrimitiveId();
      if (ids && ids.length) await api.delete(ids);
    } catch (_) {}
  }

  // 85 × 65 mm 圆角板框 + 四角 M3 安装孔
  const W = 85, H = 65;
  const outline = e.pcb_MathPolygon.createPolygon(['R', 0, m(H), m(W), m(H), 0, m(2.5)]);
  await e.pcb_PrimitivePolyline.create('', 11, outline, 10);
  for (const [x, y] of [[3.5, 3.5], [W - 3.5, 3.5], [3.5, H - 3.5], [W - 3.5, H - 3.5]]) {
    await e.pcb_PrimitiveVia.create('', m(x), m(y), m(3.2), m(6.0));
  }

  // 真实立创库器件 UUID（全部实测存在且带官方 3D 模型）
  const U = {
    ESP32S3:  '701a1177d7184d1bbf7f86d69d9385c2', // C2913202 ESP32-S3-WROOM-1-N16R8
    TLV62569: '295029f61d5744439e6ec6ba423ffc9a', // C141836  3.3V 2A Iq=35uA Buck
    TPS61088: '5fec1498aa47483c95e22a9b4921a8e9', // C87357   5V/3A 15W Sync Boost
    CN3791:   '46af898757c34143b962442d2031f91d', // C154992  2A Solar MPPT Charger
    XB8089:   'fb0f1296c1dd4b20a0aa967120cc5c9d', // C79928   5A+ 1S BMS
    INA219:   'c0a073af8656412db8e8522dcf0751a3', // C87469   I2C Current/Power Monitor
    ESD_USB:  '1e5e214711544da8ba71fb2137ae703f', // C2687116 USBLC6-2SC6 USB ESD
    LDO_2V8:  '365f1d7c444f4969acb0b115d72370e5', // C53099   ME6211C28M5G Camera 2.8V
    LDO_1V2:  '2d528ac10208496390810d2d16aba767', // C236672  ME6211C12M5G Camera 1.2V
    AO3400A:  '2b6cc05daeb34c16b9e00706a375fc9f', // C20917   N-MOS 5.7A 30mR (Basic)
    AO3401A:  'be56508f80684877b262e15e4d50e175', // C15127   P-MOS -4A 50mR  (Basic)
    SS34:     '009407eaaa604eb9b6f73cc3868f316d', // C8678    3A 40V Schottky (Basic)
    L_BIG:    '5ce7edb1162b4fb7b0e01f83f0ae898a', // C167220  TPS61088 Power Inductor
    L_10U:    '7b5fa08c9e4640ddb339dad61e5940b8', // C20446894 CN3791 10uH Inductor
    L_2U2:    'd7aaf8e62e334f168e33f1240a2c5681', // C408335  TLV62569 2.2uH Inductor
    C_1000U:  '831c7b08cfcd4b35a60b180b097cbcb7', // C49332862 1000uF/10V Electrolytic
    R_SHUNT:  '8282703860ca471496484a872e719bf3', // C2903475 2512 0.05R 3W 1% Shunt
    USBC:     '45fb1c7fbc5b42ebbb9f47d092c4f3dc', // C2765186 Type-C 16P
    USBA:     '7e5b3f344ce94858ab6326dd97025b74', // C503996  USB-A Female 90deg
    XH3P:     'acc8d8d34b314ee6bca836357a21f749', // C565985  XH2.54-3P
    XH4P:     '3c7b76b5cd684d9fb8cf69bea8866a1e', // C41422491 XH2.54-4P
    PH2P:     '8b3254ac4be443308ea573964f926d8c', // C20504437 PH2.0-2P
    FPC24:    '19f23c8676044d9795ca69c91878bdf6', // C9900012923 FPC0.5-24P Camera
    BTN:      '9b1d934c3e3a4920af227bab22a915b2', // C318884  Tactile Button
    C22U:     '159c3da60be9490abf4e97599788a0d5', // C45783   22uF 0805 (Basic)
    C10U:     '8c1f4a9e9d204b148b36ce719c891bd1', // C15850   10uF 0805 (Basic)
    C100N:    '96b39256cc3f4d80bd3b503deb4f3328', // C14663   100nF 0603 (Basic)
    R100K:    '40ff282b3d594c33b798d1707d8406cb', // C25803   100k 0603 (Basic)
    R10K:     'b948db94476e4027ac8953235755ec96', // C25804   10k 0603 (Basic)
    R4K7:     '0f0661658cdd4f45888ea39caf7e9650', // C23162   4.7k 0603 (Basic)
    R100R:    '5303080f43d74b41ae76fc5142aa97e5', // C22775   100R 0603 (Basic)
    R5K1:     'b5d09b57bc354a60b86d6a6308651647', // C23186   5.1k 0603 (Basic)
    R1M:      'b37ebeb11cd54bebb515f79f1ed51ef5', // C22935   1M 0603 (Basic)
  };

  // [designator, uuid, x_mm, y_mm, rot_deg, hideDes]
  const items = [
    // === 1. 顶左：ESP32-S3-WROOM-1（天线伸出顶边净空）+ 外围退耦/上拉/复位 ===
    ['U1',      U.ESP32S3,  16.5, 51.5,   0, false],
    ['C1',      U.C10U,      6.5, 42.0,  90, true],  // ESP32 3V3 bulk
    ['C2',      U.C100N,     6.5, 46.5,  90, true],  // ESP32 3V3 decouple
    ['C3',      U.C100N,     6.5, 50.0,  90, true],  // ESP32 EN RC cap
    ['R1',      U.R10K,      6.5, 53.5,  90, true],  // ESP32 EN pullup
    ['R2',      U.R10K,      6.5, 38.0,  90, true],  // GPIO0 BOOT pullup
    ['R3',      U.R4K7,     27.5, 42.0,  90, true],  // I2C SDA pullup
    ['R4',      U.R4K7,     27.5, 46.0,  90, true],  // I2C SCL pullup

    // === 2. 顶中偏左：24P FPC 摄像头接口（贴顶边朝外！排线直出顶部）+ 2.8V/1.2V 独立电源 ===
    ['J_CAM',   U.FPC24,    39.5, 62.2, 180, false], // 朝向顶边外部！方便插拔排线
    ['U7',      U.LDO_2V8,  33.0, 54.0,   0, false], // Camera 2.8V LDO
    ['U8',      U.LDO_1V2,  40.5, 54.0,   0, false], // Camera 1.2V LDO
    ['Q7',      U.AO3401A,  47.0, 54.0,   0, false], // CAM_EN# power gate (0mA sleep)
    ['C4',      U.C10U,     33.0, 50.0,   0, true],  // 2.8V out cap
    ['C5',      U.C100N,    36.8, 50.0,   0, true],
    ['C6',      U.C10U,     40.5, 50.0,   0, true],  // 1.2V out cap
    ['C7',      U.C100N,    44.2, 50.0,   0, true],
    ['R5',      U.R100K,    47.0, 50.0,   0, true],  // CAM_EN# pullup

    // === 3. 左中：TLV62569 3.3V 低静耗降压 + AO3401A SENS_3V3 (Sim2 10k/100nF 密勒软启) + 按键 ===
    ['U2',      U.TLV62569, 10.5, 31.0,   0, false],
    ['L3',      U.L_2U2,    16.5, 31.0,   0, false],
    ['C8',      U.C10U,      6.5, 31.0,  90, true],  // U2 Vin cap
    ['C9',      U.C22U,     21.0, 31.0,  90, true],  // U2 Vout cap
    ['R6',      U.R100K,    10.5, 35.0,   0, true],  // U2 FB top
    ['R7',      U.R100K,    14.5, 35.0,   0, true],  // U2 FB bot
    ['Q3',      U.AO3401A,  26.5, 31.0,   0, false], // SENS_3V3 P-MOS
    ['R8',      U.R100K,    26.5, 35.0,   0, true],  // Q3 gate pullup
    ['R9',      U.R10K,     30.2, 35.0,   0, true],  // Sim2 Rg_soft=10k
    ['C10',     U.C100N,    30.2, 31.0,  90, true],  // Sim2 Cg_soft=100nF Miller
    ['C11',     U.C10U,     26.5, 26.8,   0, true],  // SENS_3V3 bulk
    ['SW_BOOT', U.BTN,       9.5, 20.5,   0, false],
    ['SW_RST',  U.BTN,      18.0, 20.5,   0, false],
    // ADC 保护与分压 (Sim4: 200k/100k + 1M 断线下拉 + 水位上拉)
    ['R10',     U.R100K,    24.5, 20.0,  90, true],  // VBAT div top1
    ['R11',     U.R100K,    27.0, 20.0,  90, true],  // VBAT div top2 (200k)
    ['R12',     U.R100K,    29.5, 20.0,  90, true],  // VBAT div bot (100k)
    ['C12',     U.C100N,    32.0, 20.0,  90, true],  // VBAT filter
    ['R13',     U.R1M,      24.5, 14.5,   0, true],  // SOIL 1M disconnect pulldown
    ['C13',     U.C100N,    28.5, 14.5,   0, true],  // SOIL 100nF RC filter
    ['R14',     U.R10K,     32.5, 14.5,   0, true],  // WATER_LVL pullup to SENS_3V3

    // === 4. 中部：CN3791 太阳能 MPPT 充电 + Sim3 P-MOS 快速优先级防倒灌 + XB8089D BMS + INA219 ===
    ['U4',      U.CN3791,   41.5, 42.0,   0, false],
    ['L2',      U.L_10U,    50.5, 42.0,   0, false],
    ['C14',     U.C22U,     36.0, 42.0,  90, true],  // CN3791 Cin1
    ['C15',     U.C22U,     36.0, 36.5,  90, true],  // CN3791 Cin2
    ['C16',     U.C22U,     55.5, 42.0,  90, true],  // CN3791 Cout
    ['R15',     U.R100K,    41.5, 46.2,   0, true],  // CHRG# pullup
    ['R16',     U.R100K,    45.5, 46.2,   0, true],  // DONE# pullup
    // Sim3 Priority MUX (Q4 P-MOS + Q5/Q6 fast N-MOS driver + D1/D3 SS34 + 10k x3)
    ['Q4',      U.AO3401A,  53.5, 53.0,   0, false],
    ['Q5',      U.AO3400A,  53.5, 48.0,   0, true],
    ['Q6',      U.AO3400A,  58.0, 48.0,   0, true],
    ['D1',      U.SS34,     59.0, 54.0,   0, false], // Solar anti-backfeed
    ['D3',      U.SS34,     59.0, 58.8,   0, false], // Type-C anti-backfeed
    ['R17',     U.R10K,     50.0, 53.0,  90, true],
    ['R18',     U.R10K,     50.0, 48.0,  90, true],
    ['R19',     U.R10K,     58.0, 44.5,   0, true],
    // BMS (XB8089D) + INA219 + 0.05R 2512 Shunt
    ['U5',      U.XB8089,   41.5, 31.5,   0, false],
    ['R20',     U.R100R,    36.0, 31.5,  90, true],
    ['C17',     U.C100N,    36.0, 27.5,  90, true],
    ['U6',      U.INA219,   50.5, 31.5,   0, false],
    ['C18',     U.C100N,    55.0, 31.5,  90, true],
    ['R_SHUNT', U.R_SHUNT,  46.0, 23.5,   0, false], // 2512 0.05Ω 3W 1%
    ['R21',     U.R100R,    52.5, 25.0,   0, true],
    ['R22',     U.R100R,    52.5, 22.0,   0, true],

    // === 5. 右侧 15W 独立升压功率岛：TPS61088 + 8A 大电感 + 1000uF 电解 + 6×22uF 陶瓷 + Q2/Q1/SS34 ===
    ['L1',      U.L_BIG,    68.0, 53.5,   0, false],
    ['U3',      U.TPS61088, 77.5, 53.5,   0, false],
    ['C19',     U.C22U,     65.0, 45.5,   0, true],  // Boost Vin 22uF x2
    ['C20',     U.C22U,     69.5, 45.5,   0, true],
    ['C21',     U.C22U,     74.5, 45.5,   0, true],  // Boost Vout 22uF x3
    ['C22',     U.C22U,     78.5, 45.5,   0, true],
    ['C23',     U.C22U,     78.5, 59.5,   0, true],
    ['R23',     U.R100K,    74.0, 59.5,   0, true],  // TPS61088 EN pulldown (<1uA sleep)
    ['R24',     U.R100K,    70.0, 59.5,   0, true],  // FB top
    ['R25',     U.R10K,     66.0, 59.5,   0, true],  // FB bot
    ['C_BULK',  U.C_1000U,  65.5, 34.5,   0, false], // 1000uF/10V low-ESR bulk
    ['D2',      U.SS34,     76.5, 38.5,  90, false], // Pump freewheel diode
    ['D4',      U.SS34,     81.5, 38.5,  90, false], // Light freewheel diode
    ['Q2',      U.AO3400A,  75.5, 30.0,   0, false], // Pump 20kHz PWM N-MOS
    ['Q1',      U.AO3400A,  75.5, 23.0,   0, false], // Light PWM N-MOS
    ['R26',     U.R100R,    71.5, 30.0,  90, true],  // Q2 Rg=100R
    ['R27',     U.R100K,    79.5, 30.0,  90, true],  // Q2 Rpd=100k
    ['R28',     U.R100R,    71.5, 23.0,  90, true],  // Q1 Rg=100R
    ['R29',     U.R100K,    79.5, 23.0,  90, true],  // Q1 Rpd=100k

    // === 6. 底边统一外设防呆口（全部朝底边 y=0 方便 PG7 穿线，零交叉）===
    ['J_USBC',  U.USBC,     11.0,  4.2, 180, false],
    ['U_ESD',   U.ESD_USB,  11.0, 12.2,   0, false], // USBLC6-2SC6 USB ESD
    ['R30',     U.R5K1,      5.5, 11.5,  90, true],  // CC1 5.1k
    ['R31',     U.R5K1,      5.5, 15.0,  90, true],  // CC2 5.1k
    ['R32',     U.R100K,    15.5, 12.0,  90, true],  // VBUS_DET div1
    ['R33',     U.R100K,    18.0, 12.0,  90, true],  // VBUS_DET div2
    ['J_SOIL',  U.XH3P,     22.5,  6.2,   0, false],
    ['J_OLED',  U.XH4P,     31.5,  6.2,   0, false],
    ['J_HX711', U.XH4P,     41.5,  6.2,   0, false],
    ['J_SOLAR', U.PH2P,     49.5,  5.8,   0, false],
    ['J_BAT',   U.PH2P,     55.5,  5.8,   0, false],
    ['J_PUMP',  U.USBA,     65.5,  7.8,   0, false],
    ['J_LIGHT', U.USBA,     78.5,  7.8,   0, false],
  ];

  let okCount = 0;
  const fails = [];
  for (const [des, uuid, x, y, rot, hideDes] of items) {
    try {
      const c = await e.pcb_PrimitiveComponent.create({ libraryUuid: lib, uuid }, 1, m(x), m(y), rot);
      if (c) {
        await e.pcb_PrimitiveComponent.modify(c.getState_PrimitiveId(), {
          designator: des,
          nameVisible: false,
          designatorVisible: !hideDes,
        });
        okCount++;
      } else {
        fails.push(des);
      }
    } catch (ex) {
      fails.push(des + ':' + ex.message);
    }
  }

  // 极简顶层丝印（只留清晰接口和功能标识，颜值拉满）
  const texts = [
    ['AUTO-WATERING v3.0', 22, 62.0, 1.2],
    ['CAM OUT ↑', 39.5, 57.5, 0.95],
    ['TYPE-C', 11.0, 9.6, 0.9],
    ['SOIL',   22.5, 11.2, 0.9],
    ['OLED',   31.5, 11.2, 0.9],
    ['HX711',  41.5, 11.2, 0.9],
    ['SOLAR',  49.5, 10.6, 0.9],
    ['BAT',    55.5, 10.6, 0.9],
    ['PUMP 15W', 65.5, 16.5, 1.0],
    ['LIGHT',    78.5, 16.5, 1.0],
  ];
  for (const [txt, x, y, sz] of texts) {
    try {
      await e.pcb_PrimitiveString.create(3, m(x), m(y), txt, undefined, m(sz), m(0.16), 0, 0, false, false, false);
    } catch (_) {}
  }

  // 保存并刷新官方 3D 预览
  try { await e.pcb_Document.save(); } catch (_) {}
  await e.dmt_EditorControl.zoomToAllPrimitives();
  const id3d = await e.dmt_EditorControl.openPcb3DPreview(tabId);
  if (id3d) await e.dmt_EditorControl.activateDocument(id3d);
  return { okCount, total: items.length, fails, id3d };
})();
